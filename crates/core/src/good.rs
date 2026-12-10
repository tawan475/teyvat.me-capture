// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475
// Portions copyright (c) 2025 Erik Gilling and irminsul contributors
// See THIRD_PARTY_NOTICES.md.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Substat {
    pub key: String,
    pub value: f32,
    pub initial_value: f32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub set_key: String,
    pub slot_key: String,
    pub level: u32,
    pub rarity: u32,
    pub main_stat_key: String,
    pub location: String,
    pub lock: bool,
    pub substats: Vec<Substat>,

    // GOOD v3 fields.
    pub total_rolls: u32,
    pub astral_mark: bool,
    pub elixir_crafted: bool,
    pub unactivated_substats: Vec<Substat>,

    /// Every substat roll in the game's order (`append_prop_id_list`), two
    /// digits a roll: the line (index into `substats`) and the tier (1 =
    /// the stat's lowest roll at this rarity). `None` when any roll's id is
    /// unknown or the piece has no rolls: a partial list is never written.
    /// In every export, not only tracker uploads (contract: gi_rolls v1).
    #[serde(rename = "gi_rolls", skip_serializing_if = "Option::is_none", default)]
    pub gi_rolls: Option<String>,

    /// The game's id of this piece, as a decimal string (a u64 does not fit a
    /// JavaScript number): what live sync names it by (`delta.rs`). Tracker
    /// uploads only (`ExportSettings::item_guids`); omitted elsewhere. Not
    /// camelCase: Teyvat.me's own keys keep their `gi_` names.
    #[serde(rename = "gi_guid", skip_serializing_if = "Option::is_none", default)]
    pub gi_guid: Option<String>,
    /// EXP toward the next level, as the game holds it (0 at +0 and at the
    /// cap). Tracker uploads only, like `gi_guid`.
    #[serde(rename = "gi_exp", skip_serializing_if = "Option::is_none", default)]
    pub gi_exp: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Weapon {
    pub key: String,
    pub level: u32,
    pub ascension: u32,
    pub refinement: u32,
    pub location: String,
    pub lock: bool,
    /// The game's id of this weapon; see [`Artifact::gi_guid`].
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_guid: Option<String>,
    /// EXP toward the next level; see [`Artifact::gi_exp`].
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_exp: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TalentLevel {
    pub auto: u32,
    pub skill: u32,
    pub burst: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Character {
    pub key: String,
    pub level: u32,
    pub constellation: u32,
    pub ascension: u32,
    pub talent: TalentLevel,
}

/// `skip_serializing_if` for [`Good::leyline`].
fn is_zero(value: &u32) -> bool {
    *value == 0
}

thread_local! {
    /// The GOOD sections [`Good::upload_json`] is leaving out right now, as
    /// bits (characters 1, artifacts 2, weapons 4, materials 8). Zero
    /// everywhere else, so every other serialisation writes all four.
    static OMITTED_SECTIONS: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

fn section_omitted(bit: u8) -> bool {
    OMITTED_SECTIONS.with(|omitted| omitted.get() & bit != 0)
}

fn omit_characters(_: &Vec<Character>) -> bool {
    section_omitted(1)
}

fn omit_artifacts(_: &Vec<Artifact>) -> bool {
    section_omitted(2)
}

fn omit_weapons(_: &Vec<Weapon>) -> bool {
    section_omitted(4)
}

fn omit_materials(_: &HashMap<String, u32>) -> bool {
    section_omitted(8)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Good {
    pub format: String,
    pub version: u32,
    pub source: String,
    /// The Leyline version ([`crate::LEYLINE_VERSION`]) every export carries.
    /// Teyvat.me's own key, not GOOD's (GOOD readers skip it). A file from
    /// before it existed reads as 0, and 0 is never written back.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub leyline: u32,
    // The four GOOD sections are always written, except by
    // [`Good::upload_json`] for one the user does not share.
    #[serde(default, skip_serializing_if = "omit_characters")]
    pub characters: Vec<Character>,
    #[serde(default, skip_serializing_if = "omit_artifacts")]
    pub artifacts: Vec<Artifact>,
    #[serde(default, skip_serializing_if = "omit_weapons")]
    pub weapons: Vec<Weapon>,
    #[serde(default, skip_serializing_if = "omit_materials")]
    pub materials: HashMap<String, u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gi_achievements: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<u64>,

    // Teyvat.me's own additions. Not GOOD -- Genshin Optimizer owns that schema
    // -- so they ride as top-level keys of their own, like `gi_achievements`,
    // and come after every GOOD field: with all of them `None` the JSON is
    // byte for byte what it was before they existed. The tracker's importers
    // ignore top-level keys they do not know, so each can ship before the
    // tracker reads it. Append only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gi_player: Option<GiPlayer>,
    /// When each achievement in `gi_achievements` was finished, in unix
    /// seconds, keyed by achievement id (a JSON object key, so a string). Only
    /// achievements the game sent a plausible finish time for: a subset of
    /// `gi_achievements`, never more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gi_achievement_times: Option<BTreeMap<u32, u32>>,
    /// Per-character values GOOD has no place for, keyed by the same GOOD key
    /// the character has in `characters` (Traveler with its element suffix).
    /// Only characters with at least one known value appear.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gi_characters: Option<BTreeMap<String, GiCharacter>>,
    /// The Travel Accounts book, as the game last sent it. Omitted when the
    /// book's data was not captured, never sent empty: an absent key leaves
    /// the tracker's copy alone and keeps the content hash of a file without
    /// it unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gi_anecdotes: Option<GiAnecdotes>,
    /// Why this snapshot was taken and which play session it belongs to
    /// (live sync, plan section 5.1). Tracker uploads only.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_capture: Option<GiCapture>,
    /// The planner's routine (commissions, the Abyss, expeditions...), as the
    /// game last sent each part. Omitted when none was captured, and each
    /// part omitted when it was not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gi_tasks: Option<GiTasks>,
    /// What the player has collected (the Radiant Spincrystals so far).
    /// Omitted when none of it was captured, and each part when it was not.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_collections: Option<GiCollections>,
    /// What the characters own and wear: outfits, wind gliders, weapon skins,
    /// sprint trails, and the saved teams. Omitted when none was captured.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_wardrobe: Option<GiWardrobe>,
    /// How far each unfinished achievement is (those with a total).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_achievement_progress: Option<BTreeMap<u32, GiAchievementProgress>>,
    /// The count the game holds for each finished achievement it sent one
    /// for, by achievement id (contract v1): it keeps running past the goal.
    /// Omitted when there is none, never `{}`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_achievement_counts: Option<BTreeMap<u32, u32>>,
    /// The events running when the game was asked (right after login), by
    /// event id, with their progress counters.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_events: Option<BTreeMap<u32, GiEvent>>,
    /// The Serenitea Pot (its Trust Rank follows from `gi_tasks.realm.limit`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_teapot: Option<GiTeapot>,
    /// Miliastra Wonderland.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_miliastra: Option<GiMiliastra>,
    /// Exploration: the Statues of The Seven, offerings, map points,
    /// exploration progress and reputation, as the game last sent each part.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_exploration: Option<GiExploration>,
    /// Endgame: the Imaginarium Theater's season state and the Stygian
    /// Onslaught's records, as the game last sent each.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_endgame: Option<GiEndgame>,
    /// The real tiered chests this login's packets showed in the player's
    /// own world: those still closed, and those opened while Capture ran
    /// (contract v1). Tracker uploads only: never in a file saved to a
    /// folder or the clipboard ([`crate::player_data::ExportSettings`]'s
    /// `chests`). Omitted when nothing was seen, never `{}`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_chests: Option<GiChests>,
    /// The world objects whose state says whether a puzzle is done, as
    /// this login's packets showed them (`gi_objects`, contract v1). Like
    /// `gi_chests`: tracker uploads only, omitted when nothing was seen.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_objects: Option<GiObjects>,
    /// The parts the user does not share with the tracker
    /// ([`crate::sharing`]), by name; empty when all are shared. Tracker
    /// uploads only: never in a file saved to a folder.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gi_off: Option<Vec<String>>,
}

impl Good {
    /// The JSON of a tracker upload: as `serde_json::to_string`, but a GOOD
    /// section `gi_off` names is left out, not written empty, so the tracker
    /// never reads "not shared" as "the account has none". Byte for byte
    /// the plain serialisation when no GOOD section is off.
    pub fn upload_json(&self) -> serde_json::Result<String> {
        let off = |name: &str| {
            self.gi_off
                .as_ref()
                .is_some_and(|names| names.iter().any(|n| n == name))
        };
        let bits = u8::from(off("characters"))
            | u8::from(off("artifacts")) << 1
            | u8::from(off("weapons")) << 2
            | u8::from(off("materials")) << 3;
        // Put back even if serialising panics.
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                OMITTED_SECTIONS.with(|omitted| omitted.set(0));
            }
        }
        let _reset = Reset;
        OMITTED_SECTIONS.with(|omitted| omitted.set(bits));
        serde_json::to_string(self)
    }
}

/// `gi_objects` (contract v1): the list omitted when empty, never `[]`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct GiObjects {
    /// The world objects that appeared this login in the player's own
    /// world, by scene, group, config, each with the state last seen.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub seen: Option<Vec<GiObject>>,
}

/// One world object, written as the contract's tuple `[scene, group,
/// config, gadget, x, y, z, state, time, family]`: `state` is the gadget's raw
/// state as last seen (what it means for a kind of object is the reader's
/// table), `time` the unix seconds it was first seen in that state this
/// login or changed to it, `family` what kind of object it is
/// (`teyvatme_game_data::object_kind`: 1 Seelie court, 2 elemental
/// monument, 3 torch puzzle, 4 desert hourglass, 5 time trial starter,
/// 6 rock pile, 7 sand pile; numbers are only appended). A tuple may grow:
/// a reader takes the first 10 numbers and ignores the rest, and refuses
/// fewer.
#[derive(Clone, Debug, PartialEq)]
pub struct GiObject {
    /// 0 when the scene is not known.
    pub scene: u32,
    pub group: u32,
    pub config: u32,
    pub gadget: u32,
    /// x, y (height), z in game units, rounded to 2 decimals.
    pub position: [f64; 3],
    pub state: u32,
    pub time: u64,
    pub family: u8,
}

impl Serialize for GiObject {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut tuple = serializer.serialize_tuple(10)?;
        tuple.serialize_element(&self.scene)?;
        tuple.serialize_element(&self.group)?;
        tuple.serialize_element(&self.config)?;
        tuple.serialize_element(&self.gadget)?;
        for coordinate in self.position {
            tuple.serialize_element(&coordinate)?;
        }
        tuple.serialize_element(&self.state)?;
        tuple.serialize_element(&self.time)?;
        tuple.serialize_element(&self.family)?;
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for GiObject {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Tuple;
        impl<'de> serde::de::Visitor<'de> for Tuple {
            type Value = GiObject;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a world object: a list of at least 10 numbers")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<GiObject, A::Error> {
                let short = |at| serde::de::Error::invalid_length(at, &self);
                let scene = seq.next_element()?.ok_or_else(|| short(0))?;
                let group = seq.next_element()?.ok_or_else(|| short(1))?;
                let config = seq.next_element()?.ok_or_else(|| short(2))?;
                let gadget = seq.next_element()?.ok_or_else(|| short(3))?;
                let mut position = [0f64; 3];
                for (at, coordinate) in position.iter_mut().enumerate() {
                    *coordinate = seq.next_element()?.ok_or_else(|| short(4 + at))?;
                }
                let state = seq.next_element()?.ok_or_else(|| short(7))?;
                let time = seq.next_element()?.ok_or_else(|| short(8))?;
                let family = seq.next_element()?.ok_or_else(|| short(9))?;
                // Later fields: read past, not kept.
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(GiObject {
                    scene,
                    group,
                    config,
                    gadget,
                    position,
                    state,
                    time,
                    family,
                })
            }
        }
        deserializer.deserialize_seq(Tuple)
    }
}

/// `gi_chests` (contract v1): each list omitted when empty, never `[]`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct GiChests {
    /// Chests that appeared this login and were still closed when the file
    /// was made, by scene, group, config.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub seen: Option<Vec<GiChest>>,
    /// Chests opened in the player's own world this login while Capture
    /// ran, oldest first (by time, group, config).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub opened: Option<Vec<GiChest>>,
}

/// One chest, written as the contract's tuple `[scene, group, config, tier,
/// x, y, z, last]`: `last` is the state last seen (`seen`) or the unix
/// seconds it was opened at (`opened`). A tuple may grow: a reader takes
/// the first 8 numbers and ignores the rest, and refuses fewer. Addition 1
/// appends element 9, `gadget`, and on an opened chest element 10, its
/// `drops`; an element of another type than expected is skipped, never a
/// reason to refuse the tuple.
#[derive(Clone, Debug, PartialEq)]
pub struct GiChest {
    /// 0 when the scene is not known.
    pub scene: u32,
    pub group: u32,
    pub config: u32,
    /// 1-5 (Common, Exquisite, Precious, Luxurious, Lv5).
    pub tier: u8,
    /// x, y (height), z in game units, rounded to 2 decimals.
    pub position: [f64; 3],
    pub last: u64,
    /// Element 9: the chest's gadget id (its model; its `_Lv` is the
    /// model's level, not always the reward tier).
    pub gadget: Option<u32>,
    /// Element 10 of an opened chest: what its opening gave, `[id1, count1,
    /// id2, count2, …]` (one pair per item id, counts summed, by item id, at
    /// most [`MAX_CHEST_DROP_PAIRS`] pairs). `None` when unknown, never
    /// empty.
    pub drops: Option<Vec<u32>>,
}

/// The most item pairs a chest's drops list.
pub const MAX_CHEST_DROP_PAIRS: usize = 32;

/// A tuple element read leniently: a value of the expected type, or
/// anything else (skipped).
#[derive(Deserialize)]
#[serde(untagged)]
enum Lenient<T> {
    Value(T),
    #[allow(dead_code)]
    Other(serde::de::IgnoredAny),
}

/// A drops array as the contract allows it, or `None` (ignored as a whole):
/// integers, pairs, counts of at least 1, at most [`MAX_CHEST_DROP_PAIRS`]
/// pairs.
fn chest_drops(numbers: Vec<u64>) -> Option<Vec<u32>> {
    if numbers.is_empty()
        || !numbers.len().is_multiple_of(2)
        || numbers.len() > 2 * MAX_CHEST_DROP_PAIRS
        || numbers.chunks(2).any(|pair| pair[1] < 1)
    {
        return None;
    }
    numbers.into_iter().map(|n| u32::try_from(n).ok()).collect()
}

impl Serialize for GiChest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let len = 8
            + usize::from(self.gadget.is_some() || self.drops.is_some())
            + usize::from(self.drops.is_some());
        let mut tuple = serializer.serialize_tuple(len)?;
        tuple.serialize_element(&self.scene)?;
        tuple.serialize_element(&self.group)?;
        tuple.serialize_element(&self.config)?;
        tuple.serialize_element(&self.tier)?;
        for coordinate in self.position {
            tuple.serialize_element(&coordinate)?;
        }
        tuple.serialize_element(&self.last)?;
        if self.gadget.is_some() || self.drops.is_some() {
            tuple.serialize_element(&self.gadget.unwrap_or(0))?;
        }
        if let Some(drops) = &self.drops {
            tuple.serialize_element(drops)?;
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for GiChest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Tuple;
        impl<'de> serde::de::Visitor<'de> for Tuple {
            type Value = GiChest;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a chest: a list of at least 8 numbers")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<GiChest, A::Error> {
                let short = |at| serde::de::Error::invalid_length(at, &self);
                let scene = seq.next_element()?.ok_or_else(|| short(0))?;
                let group = seq.next_element()?.ok_or_else(|| short(1))?;
                let config = seq.next_element()?.ok_or_else(|| short(2))?;
                let tier = seq.next_element()?.ok_or_else(|| short(3))?;
                let mut position = [0f64; 3];
                for (at, coordinate) in position.iter_mut().enumerate() {
                    *coordinate = seq.next_element()?.ok_or_else(|| short(4 + at))?;
                }
                let last = seq.next_element()?.ok_or_else(|| short(7))?;
                let mut gadget = None;
                let mut drops = None;
                if let Some(element) = seq.next_element::<Lenient<u32>>()? {
                    if let Lenient::Value(id) = element {
                        gadget = Some(id);
                    }
                    if let Some(Lenient::Value(numbers)) =
                        seq.next_element::<Lenient<Vec<u64>>>()?
                    {
                        drops = chest_drops(numbers);
                    }
                }
                // Later fields: read past, not kept.
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(GiChest {
                    scene,
                    group,
                    config,
                    tier,
                    position,
                    last,
                    gadget,
                    drops,
                })
            }
        }
        deserializer.deserialize_seq(Tuple)
    }
}

/// `gi_endgame` (contract v1, append fields only).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiEndgame {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub theater: Option<GiTheater>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub stygian: Option<GiStygian>,
    /// Since 1.17.21: the Spiral Abyss's record book.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub abyss: Option<GiAbyssBook>,
}

/// The Spiral Abyss's record book (the Challenge Summary), as listed when it
/// is opened: one entry per period played, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiAbyssBook {
    pub periods: Vec<GiAbyssRecord>,
}

/// One period's record: `TowerScheduleExcelConfigData.scheduleId`, the
/// deepest descent (floor and chamber), the stars, the game's five figures
/// (each absent when the game sent it empty, or when the message's layout
/// is not one Teyvat.me knows the labels of) and the characters picked most,
/// with how often.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiAbyssRecord {
    pub season: u32,
    pub floor: u32,
    pub chamber: u32,
    pub stars: u32,
    /// Most Defeats.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub defeats: Option<GiFigure>,
    /// Strongest Single Strike.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub strike: Option<GiFigure>,
    /// Most Damage Taken.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub damage_taken: Option<GiFigure>,
    /// Elemental Skills Unleashed.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub skills: Option<GiFigure>,
    /// Elemental Bursts Unleashed.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub bursts: Option<GiFigure>,
    pub picked: Vec<GiAbyssPick>,
}

/// A character the game lists as picked in a period, with how often.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiAbyssPick {
    pub key: String,
    pub times: u32,
}

/// The Imaginarium Theater's season running, as of the login (and of
/// opening the Theater): `RoleCombatScheduleExcelConfigData.scheduleId`, the
/// difficulty chosen (`RoleCombatDifficultyExcelConfigData.difficultyId`,
/// and its `difficultyLevel` 1 Easy … 5 Lunar Mode when the game data knows
/// the row), the acts cleared (0 until the season's run is over) and, since
/// 1.17.19, the Star Challenge Stellas: earned, possible, and the acts
/// earned on (absent when the message does not tell them apart).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiTheater {
    pub season: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub difficulty: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub level: Option<u32>,
    pub acts: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub stars: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub max_stars: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub starred_acts: Option<Vec<u32>>,
    /// The Lunar Arcana held, since 1.17.31: card number (1-22, the card's
    /// row in `RoleCombatTarotCardExcelConfigData`) to copies held; empty
    /// when none are.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub arcana: Option<BTreeMap<u32, u32>>,
}

/// The Stygian Onslaught's records, as the game lists them when its menu
/// is opened: one per season and run kind.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiStygian {
    pub records: Vec<GiStygianRecord>,
}

/// One record: `LeyLineChallengeExcelConfigData.scheduleId`, the difficulty
/// (1-6), when it was set (unix seconds), whether it was a co-op run, and
/// each boss fight.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiStygianRecord {
    pub season: u32,
    pub difficulty: u32,
    pub at: u64,
    pub coop: bool,
    pub fights: Vec<GiStygianFight>,
    /// A co-op run's players in the game's order (1P, 2P…), since 1.17.20:
    /// position, whether it is the account, the profile picture and the
    /// nickname when the game sent them. Never a UID.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub players: Option<Vec<GiStygianPlayer>>,
}

/// A player of a co-op record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiStygianPlayer {
    /// The position, 1-4 (the game's 1P-4P).
    pub p: u32,
    /// The account's own place in the run.
    #[serde(rename = "self")]
    pub is_self: bool,
    /// `ProfilePictureExcelConfigData.id`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub picture: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub nickname: Option<String>,
}

/// One player's characters in a fight, as the record holds them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiStygianPlayerTeam {
    /// The player's position (`GiStygianPlayer.p`).
    pub p: u32,
    pub team: Vec<GiStygianMember>,
}

/// A character as it was when the record was set (GOOD key); level and
/// constellation when the message told them apart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiStygianMember {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub level: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub constellation: Option<u32>,
}

/// One boss fight of a record: its time in seconds (0 when not finished),
/// whether it was finished, the account's own team (GOOD character keys),
/// the fight's figures when the game sent them and, since 1.17.20, every
/// player's characters by position (other players' UIDs are never exported).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiStygianFight {
    pub time: u32,
    pub done: bool,
    pub team: Vec<String>,
    /// The strongest single strike.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub strike: Option<GiFigure>,
    /// The highest total damage dealt by one character.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub damage: Option<GiFigure>,
    /// Since 1.17.20: every player's characters, by position (a solo run's
    /// one entry is the account's), with the record's own level and
    /// constellation. Absent when the record's player list did not read.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub players: Option<Vec<GiStygianPlayerTeam>>,
}

/// A figure and, when the game leaves no doubt which, the character it
/// belongs to (GOOD key).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiFigure {
    pub value: u64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub by: Option<String>,
}

/// `gi_collections`: what the player has collected, each part as the game
/// last sent it in full (at login). Append fields only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiCollections {
    /// The Radiant Spincrystals in the Serenitea Pot's music list, by item id
    /// (141001 = "Radiant Spincrystal 1"), ascending.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub spincrystals: Option<Vec<u32>>,
    /// The Archive's unlocked entries by tab (`quests`, `weapons`,
    /// `livingBeings`, `materials`, `books`, `tutorials`, `viewpoints`,
    /// `artifacts`), codex ids ascending.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub archive: Option<BTreeMap<String, Vec<u32>>>,
    /// By Living Beings codex id: enemies defeated, creatures captured. Only
    /// the ones with a count; `captured` left out at 0.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub defeats: Option<BTreeMap<u32, GiDefeats>>,
    /// The Adventurer Handbook.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub handbook: Option<GiHandbook>,
    /// Aranara collections by collection type, then id: `none`,
    /// `collectable`, `collected` or `finished`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub aranara: Option<BTreeMap<u32, BTreeMap<u32, String>>>,
    /// Genius Invokation TCG.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tcg: Option<GiTcg>,
    /// Every recipe unlocked → its proficiency (0 when none yet; the most is
    /// in the game data).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub recipes: Option<BTreeMap<u32, u32>>,
    /// Hangout Events by chapter.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub hangouts: Option<BTreeMap<u32, GiHangout>>,
    /// Every monster seen (monster ids, ascending).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub monsters_seen: Option<Vec<u32>>,
    /// Furnishing blueprints learned (the furnishings' item ids, ascending).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub blueprints: Option<Vec<u32>>,
    /// Recipes unlocked at the crafting bench, the blacksmith and processing.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub crafting: Option<GiCrafting>,
    /// The music game's songs by beatmap id.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub music_game: Option<BTreeMap<u32, GiSong>>,
    /// Furnishing sets learned (`FurnitureSuiteExcelConfigData` ids).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub furnishing_sets: Option<Vec<u32>>,
    /// Companions' rewards collected in the Serenitea Pot (`HomeWorldEventExcelConfigData` ids).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub companion_rewards: Option<Vec<u32>>,
    /// NPCs met (`NpcFirstMetExcelConfigData` ids).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub npcs_met: Option<Vec<u32>>,
    /// Every parent quest touched (Capture 1.17.0).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub quests: Option<GiQuests>,
}

/// `gi_collections.quests`: parent quest ids (`MainQuestExcelConfigData`),
/// ascending, from the login's list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiQuests {
    pub finished: Vec<u32>,
    /// Accepted, not finished; left out when there are none.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub active: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiSong {
    /// Best score; absent when never played.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub score: Option<u32>,
    /// Its reward taken.
    pub claimed: bool,
}

/// `gi_collections.crafting`: recipe ids unlocked, ascending, by bench.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiCrafting {
    /// `CombineExcelConfigData` ids.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub crafting: Option<Vec<u32>>,
    /// `ForgeExcelConfigData` ids.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub forging: Option<Vec<u32>>,
    /// `CompoundExcelConfigData` ids.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub processing: Option<Vec<u32>>,
}

/// One Hangout Event chapter.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiHangout {
    /// `closed`, `locked` (its conditions not met), `open` or `accepted`;
    /// absent when it could not be read.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub state: Option<String>,
    /// By ending: `locked` (not seen), `unclaimed` (seen, reward waiting) or
    /// `claimed`.
    pub endings: BTreeMap<u32, String>,
    /// Pictures unlocked, ascending.
    pub pictures: Vec<u32>,
    /// Pictures the chapter has.
    pub pictures_total: u32,
}

impl GiCollections {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiDefeats {
    pub defeated: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub captured: Option<u32>,
}

/// A Handbook chapter's or target's progress. `state`: `open`, `complete`
/// (done, reward not taken) or `claimed`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiProgress {
    pub progress: u32,
    pub total: u32,
    pub state: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiHandbook {
    /// By chapter id.
    pub chapters: BTreeMap<u32, GiProgress>,
    /// By the target's quest id.
    pub targets: BTreeMap<u32, GiHandbookTarget>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiHandbookTarget {
    #[serde(flatten)]
    pub progress: GiProgress,
    pub chapter: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiTcg {
    /// Cards owned by card id (character cards below 10000).
    pub cards: BTreeMap<u32, GiTcgCard>,
    /// Saved decks by id; `name` is the player's own text.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub decks: Option<BTreeMap<u32, GiTcgDeck>>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub current_deck: Option<u32>,
    /// Challenge levels played, by level id (`GCGLevelExcelConfigData`): the
    /// challenge ids finished in each.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub levels: Option<BTreeMap<u32, Vec<u32>>>,
    /// Boss challenges unlocked (`GCGBossLevelExcelConfigData` ids).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub bosses: Option<Vec<u32>>,
    /// The Tavern: by character, the level ids unlocked with them.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tavern: Option<BTreeMap<u32, Vec<u32>>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiTcgCard {
    pub count: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub proficiency: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiTcgDeck {
    pub name: String,
    pub characters: Vec<u32>,
    pub cards: Vec<u32>,
    pub valid: bool,
}

/// `gi_miliastra`: Miliastra Wonderland. Append fields only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiMiliastra {
    /// Cosmetics owned (outfits, effects...) by id: when each was obtained,
    /// 0 when the game sent no time.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cosmetics: Option<BTreeMap<u32, u32>>,
}

/// `gi_teapot`: the Serenitea Pot. Append fields only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiTeapot {
    /// Comfort by realm (`HomeWorldModuleExcelConfigData` id).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub comfort: Option<BTreeMap<u32, GiComfort>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiComfort {
    /// The mansion's comfort.
    pub mansion: u32,
    /// Each outdoor block's.
    pub blocks: Vec<u32>,
}

/// One event running.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiEvent {
    /// This run of it (the event id times 1000 plus the run).
    pub schedule: u32,
    pub start: u32,
    pub end: u32,
    /// Its progress counters by watcher id; absent when it has none.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub progress: Option<BTreeMap<u32, GiEventProgress>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiEventProgress {
    pub progress: u32,
    pub total: u32,
    /// Its reward taken.
    pub claimed: bool,
}

/// One unfinished achievement's progress.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiAchievementProgress {
    pub progress: u32,
    pub total: u32,
}

/// `gi_wardrobe`: what the characters own and wear, as the game last sent it
/// (at login). Append fields only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiWardrobe {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub outfits: Option<GiWardrobeKind>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gliders: Option<GiWardrobeKind>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub weapon_skins: Option<GiWardrobeKind>,
    /// Sprint trails.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub trails: Option<GiWardrobeKind>,
    /// Saved teams by slot; `name` is the player's own text.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub teams: Option<BTreeMap<u32, GiTeam>>,
    /// The team slot in use.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub current_team: Option<u32>,
    /// Owned namecards' item ids, ascending. The game sends the list only
    /// when the player opens the namecard picker, so absent means "not seen
    /// in this login", never "owns none".
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub namecards: Option<Vec<u32>>,
}

impl GiWardrobe {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiWardrobeKind {
    /// Owned ids, ascending.
    pub owned: Vec<u32>,
    /// Who wears which, by character key.
    pub worn: BTreeMap<String, u32>,
    /// Owned only until then (trial weapon skins), unix seconds.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub expires: Option<BTreeMap<u32, u32>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiTeam {
    pub name: String,
    pub characters: Vec<String>,
}

/// `gi_exploration` (see `docs/leyline.d.ts`). Ids are the game's; keys
/// are JSON strings. Each part omitted when it was not captured.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiExploration {
    /// By city (`CityConfigData`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statues: Option<BTreeMap<u32, GiStatue>>,
    /// Level by offering (`OfferingOpenStateConfigData`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offerings: Option<BTreeMap<u32, u32>>,
    /// By scene: map points unlocked and areas revealed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenes: Option<BTreeMap<u32, GiScene>>,
    /// Exploration points by area (`WorldAreaConfigData.areaID1`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explore: Option<BTreeMap<u32, u32>>,
    /// Reputation level by city.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reputation: Option<BTreeMap<u32, u32>>,
    /// Domains whose first-clear reward was taken (`DungeonEntryExcelConfigData` ids).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub domains_cleared: Option<Vec<u32>>,
    /// Natlan's tribal chapters (`TribalQuestChapterExcelConfigData` ids).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tribal_chapters: Option<BTreeMap<u32, GiTribalChapter>>,
}

/// One tribal chapter: `notOpen`, `locked`, `open` or `finished`, and when it
/// started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiTribalChapter {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub started_at: Option<u32>,
}

impl GiExploration {
    pub fn is_empty(&self) -> bool {
        self.statues.is_none()
            && self.offerings.is_none()
            && self.scenes.is_none()
            && self.explore.is_none()
            && self.reputation.is_none()
            && self.domains_cleared.is_none()
            && self.tribal_chapters.is_none()
    }
}

/// One Statue of The Seven.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct GiStatue {
    pub level: u32,
    /// Oculi given toward the next level.
    pub oculi: u32,
}

/// One scene's map.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct GiScene {
    /// Map points unlocked (waypoints, statues, domains...), sorted.
    pub points: Vec<u32>,
    /// Map areas revealed, sorted.
    pub areas: Vec<u32>,
}

/// `gi_capture`: why a tracker snapshot was taken, and which game login it
/// belongs to. A wire contract with the tracker (`live/capture.ts`); append
/// fields and reasons only.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct GiCapture {
    /// Always 1.
    pub v: u32,
    /// `login`, `world`, `manual`, `collapse`, `logout`, `resync` or `change`.
    pub reason: String,
    /// Teyvat.me's id of this game login: 16+ characters of `[A-Za-z0-9_-]`.
    pub session: String,
    /// 1 = the first world of the login, 2+ = each later full send of the
    /// account in the same connection, by order (Teyvat.me cannot tell the
    /// player's own world from a co-op host's).
    pub world: u32,
    /// The journal this snapshot ends.
    pub journal: GiCaptureJournal,
}

/// `gi_capture.journal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct GiCaptureJournal {
    /// The last batch sent on the journal this snapshot ends (0 at login).
    pub seq: u64,
}

/// How `gi_player.uid` was found (see `PlayerData::uid_check`; logged with
/// every export, not exported): the login's token response states it, else
/// the top 32 bits of each non-zero item guid are counted, and the most
/// common value is the UID when enough items agree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UidCheck {
    /// The UID reported in `gi_player.uid`, if any.
    pub uid: Option<u32>,
    /// Where `uid` came from: `login` (the login's token response) or
    /// `items` (these item guids' vote). Absent without a UID.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub source: Option<String>,
    /// Why no UID is exported although the login's token response stated
    /// one (the characters name another and no vote they back says which).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub withheld: Option<String>,
    /// Item guids whose top half is the most common one.
    pub agreeing: usize,
    /// Item guids counted (non-zero).
    pub total: usize,
    /// The most common item guid top halves, `[top, count]`, most first.
    pub item_top_halves: Vec<(u64, usize)>,
    /// The same for avatar guids, which don't vote (field unverified).
    pub avatar_top_halves: Vec<(u64, usize)>,
    /// Items whose guid top half is not the UID, grouped (most first, at most
    /// 100 groups): what they are, to explain where they came from.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub strays: Vec<UidStray>,
}

/// Items of one kind and id whose guids carry one foreign top half.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UidStray {
    /// The guid top half (another account's UID, if the scheme holds).
    pub top: u64,
    pub item_id: u32,
    /// `material`, `weapon`, `artifact`, `furniture` or `other`.
    pub kind: String,
    /// From the game data, when it knows the item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub count: usize,
}

/// One character's entry in `gi_characters`.
///
/// Each value is omitted, never null, when it was not captured or failed its
/// plausibility check -- and for every character at once when most of them
/// failed it, since that means the field is read from the wrong place in this
/// game version.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiCharacter {
    /// Friendship level, 1..=10.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub friendship: Option<u32>,
    /// When the character joined the account, in unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obtained_at: Option<u32>,
    /// EXP toward the next level (0 at the level cap).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exp: Option<u32>,
    /// Friendship EXP toward the next friendship level (0 at 10).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub friendship_exp: Option<u32>,
}

/// `gi_anecdotes`: the Travel Accounts book. The contract with the tracker is
/// `GI_ANECDOTES.md` (v1, 2026-10-12); append fields only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiAnecdotes {
    /// Every anecdote the player has met, keyed by id (a JSON object key, so a
    /// string). An id that is absent was never met -- not "not done".
    pub anecdotes: BTreeMap<u32, GiAnecdote>,
    /// The book's unlocked area tabs, sorted and unique.
    pub unlocked_areas: Vec<u32>,
    /// The reward track. Omitted when its counters could not be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reward: Option<GiAnecdoteReward>,
    /// The last wish. Omitted when none was made (or none was read).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wish: Option<GiAnecdoteWish>,
}

/// One entry of `gi_anecdotes.anecdotes`. Both values are always written; a
/// state the game left off the wire is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiAnecdote {
    /// 3 = recorded, 2 = in progress, 0 = idle (inferred, see the contract).
    pub state: u32,
    /// Times completed; above 1 only for the repeatable loops.
    pub finish_count: u32,
}

/// `gi_anecdotes.reward`: every `target` recorded anecdotes trade for a reward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiAnecdoteReward {
    /// Which exchange is next.
    pub index: u32,
    /// Anecdotes recorded toward it.
    pub progress: u32,
    /// Anecdotes it needs (10 in 7.1).
    pub target: u32,
}

/// `gi_anecdotes.wish`: the NPC the player asked the book about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiAnecdoteWish {
    /// Omitted when no wish is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_id: Option<u32>,
    /// When the last wish was made, in unix seconds.
    pub last_wish_time: u32,
}

/// `gi_tasks`: what the planner's tasks can be ticked from. The contract with
/// the tracker is `GI_TASKS.md` (v1, 2026-10-15); append fields only. Times
/// are unix seconds. Each part is the game's state when it last sent it (at
/// login, mostly), not a live value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiTasks {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commissions: Option<GiCommissions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abyss: Option<GiAbyss>,
    /// The characters out on an expedition (an empty list: nobody is out).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expeditions: Option<Vec<GiExpedition>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub realm: Option<GiRealm>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub welkin: Option<GiWelkin>,
    /// The weapon banner's Epitomized Path, as the Wish screen last showed it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wish_path: Option<GiWishPath>,
    /// Original Resin and when the next one comes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resin: Option<GiResin>,
    /// The weekly bosses' resin discounts this week.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub weekly_bosses: Option<GiWeeklyBosses>,
    /// Adventure Ranks whose reward was claimed (2-60, ascending).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ar_rewards: Option<Vec<u32>>,
    /// Login events' calendars by config id.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub sign_ins: Option<BTreeMap<u32, GiSignIn>>,
    /// When each boss and elite of the Adventurer Handbook respawns, by its
    /// Handbook id (`InvestigationMonsterConfigData`): one time per spot, unix
    /// seconds, ascending; a time already past means it is up (0: never
    /// defeated). No times: the boss is still locked behind its quest.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub respawns: Option<BTreeMap<u32, Vec<u32>>>,
    /// The Original Resin spent today (Capture 1.16.0).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub resin_spent: Option<GiResinSpent>,
    /// Paimon's Bargains as the game last showed it (Capture 1.17.2).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub bargains: Option<GiBargains>,
    /// The Parametric Transformer's recharge (Capture 1.17.24).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub transformer: Option<GiTransformer>,
}

/// `gi_tasks.transformer`: when the Parametric Transformer was last used and
/// when it is ready again (unix seconds; ready = used + its 166-hour
/// recharge). Every login says it, and so does each use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiTransformer {
    pub used_at: u32,
    pub ready_at: u32,
}

/// `gi_tasks.bargains`: Paimon's Bargains as opening it (or a purchase
/// there) last showed it. Its counts are this month's, as of `at`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiBargains {
    /// When the game said it (unix seconds).
    pub at: u32,
    /// Whether anything at all was bought there this month.
    pub bought: bool,
    /// The Fates on sale for Masterless Stardust and Starglitter.
    pub fates: Vec<GiFateStock>,
}

/// One Fate on sale in Paimon's Bargains.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiFateStock {
    /// `IntertwinedFate` or `AcquaintFate`.
    pub item: String,
    /// `MasterlessStardust` or `MasterlessStarglitter`.
    pub currency: String,
    /// How much of it one costs.
    pub cost: u32,
    /// Bought this month.
    pub bought: u32,
    /// How many a month; absent when it has no limit.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub limit: Option<u32>,
}

/// `gi_tasks.resinSpent`: the Original Resin spent on one game day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiResinSpent {
    pub value: u32,
    /// That day of the game's week, 1 (Monday) to 7.
    pub day: u32,
    /// When the game first said it (unix seconds): the day it belongs to is
    /// the game day this falls in.
    pub at: u32,
}

/// `gi_tasks.signIns`: one login event's calendar.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiSignIn {
    /// Days signed in.
    pub days: u32,
    /// Days whose reward was taken.
    pub claimed: Vec<u32>,
    pub last_at: u32,
    pub start: u32,
    pub end: u32,
}

/// `gi_tasks.weeklyBosses`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiWeeklyBosses {
    /// Discounts left this week, of `limit`. Exports without `used` (1.13.2
    /// and before) held the count used here instead.
    pub left: u32,
    /// Discounts used this week; its presence says `left` is the count left.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub used: Option<u32>,
    pub limit: u32,
    /// What a weekly boss costs with the discount, and without it.
    pub cost: u32,
    pub full_cost: u32,
}

impl GiTasks {
    pub fn is_empty(&self) -> bool {
        self.commissions.is_none()
            && self.abyss.is_none()
            && self.expeditions.is_none()
            && self.realm.is_none()
            && self.welkin.is_none()
            && self.wish_path.is_none()
            && self.resin.is_none()
            && self.weekly_bosses.is_none()
            && self.ar_rewards.is_none()
            && self.sign_ins.is_none()
            && self.respawns.is_none()
            && self.resin_spent.is_none()
            && self.bargains.is_none()
            && self.transformer.is_none()
    }
}

/// `gi_tasks.wishPath`: the weapon charted on the Epitomized Path and its Fate
/// Points.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiWishPath {
    /// The weapon's GOOD key.
    pub weapon: String,
    pub points: u32,
    pub max: u32,
}

/// `gi_tasks.resin`: Original Resin when it was read, and when the next comes
/// (unix seconds; one every 8 minutes below the cap).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiResin {
    pub value: u32,
    pub next_at: u32,
}

/// `gi_tasks.commissions`: today's Daily Commissions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiCommissions {
    pub finished: u32,
    pub total: u32,
    /// Whether Katheryne's reward for the day was taken; absent when not
    /// known (Capture 1.16.0).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub claimed: Option<bool>,
}

/// `gi_tasks.abyss`: the Spiral Abyss period running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiAbyss {
    pub start: u32,
    /// When the next period begins.
    pub end: u32,
    pub stars: u32,
    pub max_stars: u32,
}

/// One entry of `gi_tasks.expeditions`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiExpedition {
    /// The character's GOOD key. Omitted when the roster was not captured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character: Option<String>,
    /// The game's expedition id.
    pub id: u32,
    pub start: u32,
    pub hours: u32,
    /// When it is done: `start + hours`, less what a talent takes off.
    pub done_at: u32,
}

/// `gi_tasks.realm`: the Serenitea Pot's realm currency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiRealm {
    pub value: u32,
    pub limit: u32,
}

/// `gi_tasks.welkin`: the Blessing of the Welkin Moon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiWelkin {
    pub days: u32,
}

/// Account values GOOD has no place for: `gi_player`.
///
/// The numbers are the property snapshot the game sends at login, not live
/// values (resin keeps regenerating after it). Every field is omitted, never
/// null, when it was not captured or failed its plausibility check, and the
/// whole key is omitted when nothing about the account is known.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiPlayer {
    /// The account UID, from the item and avatar guids.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uid: Option<u32>,
    /// Adventure Rank.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ar: Option<u32>,
    /// Adventure EXP toward the next rank.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ar_exp: Option<u32>,
    /// World Level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wl: Option<u32>,
    /// The highest World Level the account may choose.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wl_limit: Option<u32>,
    /// Original Resin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resin: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub story_keys: Option<u32>,
    /// Maximum stamina in the game's units: 24000 is the 240 the game shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_stamina: Option<u32>,
    /// The Dimbreath dump commit the export's GOOD keys were derived from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_data: Option<String>,
    /// The in-game name.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub nickname: Option<String>,
    /// The profile's signature: "" when the profile card came without one.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub signature: Option<String>,
    /// The name card on the profile (an item id, 210001...).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name_card: Option<u32>,
    /// The profile picture, as the game sends it.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub profile_picture: Option<GiProfilePicture>,
    /// The birthday set on the profile.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub birthday: Option<GiBirthday>,
}

/// `gi_player.profilePicture`: every part optional. 7.1 sends `id` (a
/// `ProfilePictureExcelConfigData` id) and `frameId`; older clients a
/// character (`avatarId`) and its outfit (`costumeId`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiProfilePicture {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub avatar_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub costume_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub frame_id: Option<u32>,
}

/// `gi_player.birthday`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct GiBirthday {
    pub month: u32,
    pub day: u32,
}

/// GOOD key for the Traveler before their element is appended.
pub const TRAVELER_KEY: &str = "Traveler";

pub fn to_good_key(value: &str) -> String {
    let mut result = String::new();
    let mut capitalize_next = true;

    for c in value.chars() {
        if c.is_ascii_alphanumeric() {
            if capitalize_next {
                result.extend(c.to_uppercase());
                capitalize_next = false;
            } else {
                result.push(c);
            }
        } else if c == ' ' {
            capitalize_next = true;
        }
    }

    result
}

pub fn fake_uninitialized_4th_line(artifacts: Vec<Artifact>) -> Vec<Artifact> {
    artifacts
        .into_iter()
        .map(|mut arti| {
            if arti.unactivated_substats.is_empty() || arti.rarity != 5 {
                return arti;
            }
            arti.substats.push(arti.unactivated_substats.pop().unwrap());
            Artifact {
                level: 4,
                total_rolls: 4,
                // The rewritten piece's rolls no longer match its substats.
                gi_rolls: None,
                ..arti
            }
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn good_keys_strip_symbols_and_pascal_case() {
        assert_eq!(to_good_key("Chilled Meat"), "ChilledMeat");
        assert_eq!(
            to_good_key("Adventurer's Experience"),
            "AdventurersExperience"
        );
        assert_eq!(to_good_key("Traveler"), TRAVELER_KEY);
        assert_eq!(to_good_key("Gladiator's Finale"), "GladiatorsFinale");
    }

    #[test]
    fn names_with_no_ascii_alphanumerics_have_no_good_key() {
        // 16 items are literally named "？？？" (fullwidth question marks);
        // exporting them would add a `"": n` entry to GOOD `materials`.
        assert_eq!(to_good_key("？？？"), "");
        assert_eq!(to_good_key(""), "");
        assert_eq!(to_good_key("   "), "");
    }

    fn substat(key: &str) -> Substat {
        Substat {
            key: key.to_string(),
            value: 1.0,
            initial_value: 1.0,
        }
    }

    fn artifact(rarity: u32, unactivated: Vec<Substat>) -> Artifact {
        Artifact {
            set_key: "GladiatorsFinale".to_string(),
            slot_key: "flower".to_string(),
            level: 0,
            rarity,
            main_stat_key: "hp".to_string(),
            location: String::new(),
            lock: false,
            substats: vec![substat("critRate_")],
            total_rolls: 1,
            astral_mark: false,
            elixir_crafted: false,
            unactivated_substats: unactivated,
            gi_rolls: Some("01".to_string()),
            gi_guid: Some("3488998120056947072".to_string()),
            gi_exp: Some(1_250),
        }
    }

    #[test]
    fn fake_4th_line_only_promotes_five_star_artifacts_with_an_unactivated_substat() {
        let faked = fake_uninitialized_4th_line(vec![
            artifact(5, vec![substat("critDMG_")]),
            artifact(5, Vec::new()),
            artifact(4, vec![substat("critDMG_")]),
        ]);

        assert_eq!(faked[0].substats.len(), 2);
        assert_eq!(faked[0].level, 4);
        assert_eq!(faked[0].total_rolls, 4);
        assert!(faked[0].unactivated_substats.is_empty());
        // Its rolls no longer match its substats: never written.
        assert_eq!(faked[0].gi_rolls, None);

        // Untouched: nothing to promote, and not a five star.
        assert_eq!(faked[1].substats.len(), 1);
        assert_eq!(faked[1].level, 0);
        assert_eq!(faked[2].substats.len(), 1);
        assert_eq!(faked[2].level, 0);
        for untouched in &faked[1..] {
            assert_eq!(untouched.gi_rolls.as_deref(), Some("01"));
        }
    }

    /// An export with every part filled in (placeholder data).
    pub(crate) fn full_good() -> Good {
        Good {
            format: "GOOD".to_string(),
            version: 3,
            source: "Teyvat.me".to_string(),
            leyline: crate::LEYLINE_VERSION,
            characters: vec![Character {
                key: "HuTao".to_string(),
                level: 90,
                constellation: 1,
                ascension: 6,
                talent: TalentLevel {
                    auto: 10,
                    skill: 9,
                    burst: 8,
                },
            }],
            artifacts: vec![artifact(5, vec![substat("critDMG_")])],
            weapons: vec![Weapon {
                key: "StaffOfHoma".to_string(),
                level: 90,
                ascension: 6,
                refinement: 1,
                location: "HuTao".to_string(),
                lock: true,
                gi_guid: Some("3488998120056947188".to_string()),
                gi_exp: Some(0),
            }],
            materials: HashMap::from([
                ("ChilledMeat".to_string(), 12),
                ("OriginalResin".to_string(), 124),
                ("RealmCurrency".to_string(), 2_400),
            ]),
            gi_achievements: Some(vec![80001]),
            timestamp: Some(1_756_000_000_000),
            gi_player: Some(GiPlayer {
                uid: Some(811_111_111),
                ar: Some(60),
                ar_exp: Some(0),
                wl: Some(8),
                wl_limit: Some(9),
                resin: Some(124),
                story_keys: Some(3),
                max_stamina: Some(24_000),
                game_data: Some("792978e5503ecfba73dcb3562ed44a0d35a2abe2".to_string()),
                nickname: Some("player01".to_string()),
                signature: Some(String::new()),
                name_card: Some(210_001),
                profile_picture: Some(GiProfilePicture {
                    id: Some(1001),
                    ..Default::default()
                }),
                birthday: Some(GiBirthday { month: 1, day: 2 }),
            }),
            gi_achievement_times: Some(BTreeMap::from([(80001, 1_650_000_000)])),
            gi_characters: Some(BTreeMap::from([(
                "HuTao".to_string(),
                GiCharacter {
                    friendship: Some(10),
                    obtained_at: Some(1_646_092_800),
                    exp: Some(0),
                    friendship_exp: Some(0),
                },
            )])),
            gi_anecdotes: Some(GiAnecdotes {
                anecdotes: BTreeMap::from([
                    (
                        100_001,
                        GiAnecdote {
                            state: 3,
                            finish_count: 1,
                        },
                    ),
                    (
                        101_604,
                        GiAnecdote {
                            state: 0,
                            finish_count: 3,
                        },
                    ),
                ]),
                unlocked_areas: vec![1, 2, 3],
                reward: Some(GiAnecdoteReward {
                    index: 12,
                    progress: 4,
                    target: 10,
                }),
                wish: Some(GiAnecdoteWish {
                    npc_id: Some(9801),
                    last_wish_time: 1_791_000_000,
                }),
            }),
            gi_capture: Some(GiCapture {
                v: 1,
                reason: "login".to_string(),
                session: "01J9ZK5Q8W3E7R2T".to_string(),
                world: 1,
                journal: GiCaptureJournal { seq: 0 },
            }),
            gi_tasks: Some(GiTasks {
                commissions: Some(GiCommissions {
                    finished: 4,
                    total: 4,
                    claimed: None,
                }),
                abyss: Some(GiAbyss {
                    start: 1_789_502_400,
                    end: 1_792_094_399,
                    stars: 30,
                    max_stars: 36,
                }),
                expeditions: Some(vec![GiExpedition {
                    character: Some("Xiangling".to_string()),
                    id: 202,
                    start: 1_791_000_000,
                    hours: 20,
                    done_at: 1_791_072_000,
                }]),
                realm: Some(GiRealm {
                    value: 1_800,
                    limit: 2_400,
                }),
                welkin: Some(GiWelkin { days: 30 }),
                wish_path: Some(GiWishPath {
                    weapon: "StaffOfHoma".to_string(),
                    points: 1,
                    max: 1,
                }),
                resin: Some(GiResin {
                    value: 124,
                    next_at: 1_791_000_300,
                }),
                weekly_bosses: None,
                ar_rewards: None,
                sign_ins: None,
                respawns: None,
                resin_spent: None,
                bargains: None,
                transformer: None,
            }),
            gi_collections: Some(GiCollections {
                spincrystals: Some(vec![141001, 141002]),
                ..Default::default()
            }),
            gi_wardrobe: Some(GiWardrobe {
                current_team: Some(1),
                ..Default::default()
            }),
            gi_miliastra: Some(GiMiliastra {
                cosmetics: Some(BTreeMap::from([(260_087, 1_790_000_000)])),
            }),
            gi_teapot: Some(GiTeapot {
                comfort: Some(BTreeMap::from([(
                    2,
                    GiComfort {
                        mansion: 14_600,
                        blocks: vec![13_470],
                    },
                )])),
            }),
            gi_events: Some(BTreeMap::from([(
                2051,
                GiEvent {
                    schedule: 2_051_001,
                    start: 1_790_000_000,
                    end: 1_791_000_000,
                    progress: None,
                },
            )])),
            gi_achievement_progress: Some(BTreeMap::from([(
                80002,
                GiAchievementProgress {
                    progress: 3,
                    total: 10,
                },
            )])),
            gi_achievement_counts: Some(BTreeMap::from([(80001, 213)])),
            gi_exploration: Some(GiExploration {
                statues: Some(BTreeMap::from([(
                    1,
                    GiStatue {
                        level: 10,
                        oculi: 0,
                    },
                )])),
                offerings: Some(BTreeMap::from([(1, 12)])),
                scenes: Some(BTreeMap::from([(
                    3,
                    GiScene {
                        points: vec![7, 12],
                        areas: vec![1],
                    },
                )])),
                explore: Some(BTreeMap::from([(1, 278)])),
                reputation: Some(BTreeMap::from([(1, 8)])),
                domains_cleared: None,
                tribal_chapters: None,
            }),
            gi_endgame: Some(GiEndgame {
                theater: Some(GiTheater {
                    season: 31,
                    difficulty: Some(129),
                    level: Some(5),
                    acts: 10,
                    stars: Some(12),
                    max_stars: Some(12),
                    starred_acts: Some((1..=10).collect()),
                    arcana: Some(BTreeMap::from([(6, 1), (7, 2)])),
                }),
                stygian: Some(GiStygian {
                    records: vec![GiStygianRecord {
                        season: 5_269_012,
                        difficulty: 6,
                        at: 1_790_972_494,
                        coop: true,
                        fights: vec![GiStygianFight {
                            time: 51,
                            done: true,
                            team: vec!["Alhaitham".to_string()],
                            strike: Some(GiFigure {
                                value: 367_183,
                                by: Some("Alhaitham".to_string()),
                            }),
                            damage: Some(GiFigure {
                                value: 15_616_746,
                                by: None,
                            }),
                            players: Some(vec![
                                GiStygianPlayerTeam {
                                    p: 1,
                                    team: vec![GiStygianMember {
                                        key: "Furina".to_string(),
                                        level: Some(100),
                                        constellation: Some(6),
                                    }],
                                },
                                GiStygianPlayerTeam {
                                    p: 2,
                                    team: vec![GiStygianMember {
                                        key: "Alhaitham".to_string(),
                                        level: Some(90),
                                        constellation: None,
                                    }],
                                },
                            ]),
                        }],
                        players: Some(vec![
                            GiStygianPlayer {
                                p: 1,
                                is_self: false,
                                picture: Some(1023),
                                nickname: Some("Lumine".to_string()),
                            },
                            GiStygianPlayer {
                                p: 2,
                                is_self: true,
                                picture: None,
                                nickname: None,
                            },
                        ]),
                    }],
                }),
                abyss: Some(GiAbyssBook {
                    periods: vec![GiAbyssRecord {
                        season: 123,
                        floor: 12,
                        chamber: 3,
                        stars: 36,
                        defeats: Some(GiFigure {
                            value: 111,
                            by: Some("Mavuika".to_string()),
                        }),
                        strike: Some(GiFigure {
                            value: 6_424_192,
                            by: Some("Mavuika".to_string()),
                        }),
                        damage_taken: None,
                        skills: Some(GiFigure {
                            value: 85,
                            by: Some("YaeMiko".to_string()),
                        }),
                        bursts: Some(GiFigure {
                            value: 24,
                            by: Some("Columbina".to_string()),
                        }),
                        picked: vec![GiAbyssPick {
                            key: "Mavuika".to_string(),
                            times: 17,
                        }],
                    }],
                }),
            }),
            gi_chests: Some(GiChests {
                seen: Some(vec![GiChest {
                    scene: 3,
                    group: 133_001_005,
                    config: 5001,
                    tier: 1,
                    position: [2310.12, 250.5, -760.34],
                    last: 0,
                    gadget: Some(70_210_011),
                    drops: None,
                }]),
                opened: Some(vec![GiChest {
                    scene: 3,
                    group: 133_001_007,
                    config: 7004,
                    tier: 1,
                    position: [2401.0, 240.1, -802.6],
                    last: 1_796_000_000,
                    gadget: Some(70_210_011),
                    drops: Some(vec![201, 2, 202, 1234]),
                }]),
            }),
            gi_objects: Some(GiObjects {
                seen: Some(vec![GiObject {
                    scene: 3,
                    group: 133_309_394,
                    config: 394_001,
                    gadget: 70_330_331,
                    position: [-1234.5, 88.25, 2301.0],
                    state: 203,
                    time: 1_700_000_100,
                    family: 1,
                }]),
            }),
            gi_off: None,
        }
    }

    /// The JSON key names below are a cross-repo contract, not a style choice.
    ///
    /// `Good` is uploaded verbatim to the tracker's
    /// `POST /genshin-accounts-public/import-by-key`, which runs a bare
    /// `JSON.parse` and reads fields by name with no schema validation and no
    /// error on a miss (`genshin-accounts.service.ts::processImport`). So a
    /// rename here does not fail an import -- it silently drops whatever it
    /// renamed. The two easiest mistakes both look harmless in review:
    ///
    /// * adding `#[serde(rename_all = "camelCase")]` to `Good` turns
    ///   `gi_achievements` into `giAchievements`, and every snapshot then
    ///   imports zero achievements;
    /// * removing it from `Artifact` turns `setKey` into `set_key`, and every
    ///   artifact then hashes as `{"setKey":null,...}` -- one shared row for
    ///   the entire inventory.
    ///
    /// Neither raises anything anywhere. This test is the only thing that
    /// notices.
    #[test]
    fn good_json_keys_match_what_the_tracker_reads() {
        let good = full_good();

        let json = serde_json::to_value(&good).expect("Good must serialize");

        let keys = |value: &serde_json::Value| -> Vec<String> {
            let mut keys: Vec<String> = value
                .as_object()
                .expect("expected a JSON object")
                .keys()
                .cloned()
                .collect();
            keys.sort();
            keys
        };

        // `format`/`version`/`source` are inert for the tracker but are what
        // Genshin Optimizer identifies the file by, so they are part of the
        // contract too. `leyline` is the Leyline version (Teyvat.me's own).
        assert_eq!(
            keys(&json),
            [
                "artifacts",
                "characters",
                "format",
                "gi_achievement_counts",
                "gi_achievement_progress",
                "gi_achievement_times",
                "gi_achievements",
                "gi_anecdotes",
                "gi_capture",
                "gi_characters",
                "gi_chests",
                "gi_collections",
                "gi_endgame",
                "gi_events",
                "gi_exploration",
                "gi_miliastra",
                "gi_objects",
                "gi_player",
                "gi_tasks",
                "gi_teapot",
                "gi_wardrobe",
                "leyline",
                "materials",
                "source",
                "timestamp",
                "version",
                "weapons",
            ]
        );

        // CHARACTER_SCHEMA in the backend's data-packer.util.ts.
        assert_eq!(
            keys(&json["characters"][0]),
            ["ascension", "constellation", "key", "level", "talent"]
        );
        assert_eq!(
            keys(&json["characters"][0]["talent"]),
            ["auto", "burst", "skill"]
        );

        // WEAPON_SCHEMA in the backend's data-packer.util.ts.
        assert_eq!(
            keys(&json["weapons"][0]),
            [
                "ascension",
                "gi_exp",
                "gi_guid",
                "key",
                "level",
                "location",
                "lock",
                "refinement"
            ]
        );

        // The first five feed the backend's SHA-256 artifact hash; `location`,
        // `lock` and `astralMark` are its mutable live state; `totalRolls`,
        // `elixirCrafted` and `substats` are stored on the row. GOOD's
        // spelling: before 1.17.18 this was `elixerCrafted`, which Genshin
        // Optimizer ignores (a user's report, 2026-11-06); the tracker reads
        // both.
        assert_eq!(
            keys(&json["artifacts"][0]),
            [
                "astralMark",
                "elixirCrafted",
                "gi_exp",
                "gi_guid",
                "gi_rolls",
                "level",
                "location",
                "lock",
                "mainStatKey",
                "rarity",
                "setKey",
                "slotKey",
                "substats",
                "totalRolls",
                "unactivatedSubstats",
            ]
        );

        // `initialValue` is hashed alongside `key`/`value`, so renaming it
        // would re-hash every artifact in every account exactly once and
        // orphan the old rows.
        assert_eq!(
            keys(&json["artifacts"][0]["substats"][0]),
            ["initialValue", "key", "value"]
        );

        // Epoch milliseconds as a JSON number: the backend's
        // `resolveImportTimestamp` dates the snapshot by this when the
        // multipart `timestamp` field is absent.
        assert_eq!(json["timestamp"], serde_json::json!(1_756_000_000_000u64));
        assert_eq!(json["materials"]["ChilledMeat"], serde_json::json!(12));

        // Teyvat.me's own account values. The UID is a JSON number; the
        // tracker's account UID is a string of 9 or 10 digits.
        assert_eq!(
            keys(&json["gi_player"]),
            [
                "ar",
                "arExp",
                "birthday",
                "gameData",
                "maxStamina",
                "nameCard",
                "nickname",
                "profilePicture",
                "resin",
                "signature",
                "storyKeys",
                "uid",
                "wl",
                "wlLimit",
            ]
        );
        assert_eq!(json["gi_player"]["uid"], serde_json::json!(811_111_111));

        // Achievement id (a JSON object key, so a string) -> unix seconds.
        assert_eq!(
            json["gi_achievement_times"],
            serde_json::json!({ "80001": 1_650_000_000 })
        );

        // Keyed like `characters`; unix seconds for `obtainedAt`.
        assert_eq!(keys(&json["gi_characters"]), ["HuTao"]);
        assert_eq!(
            keys(&json["gi_characters"]["HuTao"]),
            ["exp", "friendship", "friendshipExp", "obtainedAt"]
        );

        // `GI_ANECDOTES.md`: anecdote ids are object keys (strings); the
        // state is written even when 0.
        assert_eq!(
            keys(&json["gi_anecdotes"]),
            ["anecdotes", "reward", "unlockedAreas", "wish"]
        );
        assert_eq!(
            json["gi_anecdotes"]["anecdotes"],
            serde_json::json!({
                "100001": { "state": 3, "finishCount": 1 },
                "101604": { "state": 0, "finishCount": 3 },
            })
        );
        assert_eq!(
            json["gi_anecdotes"]["unlockedAreas"],
            serde_json::json!([1, 2, 3])
        );
        assert_eq!(
            json["gi_anecdotes"]["reward"],
            serde_json::json!({ "index": 12, "progress": 4, "target": 10 })
        );
        assert_eq!(
            json["gi_anecdotes"]["wish"],
            serde_json::json!({ "npcId": 9801, "lastWishTime": 1_791_000_000 })
        );

        // Live sync (the tracker's `live/capture.ts` and `live/delta.ts`):
        // item guids are decimal strings, a u64 does not fit a JS number.
        assert_eq!(
            keys(&json["gi_capture"]),
            ["journal", "reason", "session", "v", "world"]
        );
        assert_eq!(keys(&json["gi_capture"]["journal"]), ["seq"]);
        assert_eq!(
            json["artifacts"][0]["gi_guid"],
            serde_json::json!("3488998120056947072")
        );
        assert_eq!(
            json["weapons"][0]["gi_guid"],
            serde_json::json!("3488998120056947188")
        );

        // `GI_TASKS.md`: unix seconds; each part omitted when not captured.
        assert_eq!(
            json["gi_tasks"],
            serde_json::json!({
                "commissions": { "finished": 4, "total": 4 },
                "abyss": {
                    "start": 1_789_502_400,
                    "end": 1_792_094_399,
                    "stars": 30,
                    "maxStars": 36,
                },
                "expeditions": [{
                    "character": "Xiangling",
                    "id": 202,
                    "start": 1_791_000_000,
                    "hours": 20,
                    "doneAt": 1_791_072_000,
                }],
                "realm": { "value": 1_800, "limit": 2_400 },
                "welkin": { "days": 30 },
                "wishPath": { "weapon": "StaffOfHoma", "points": 1, "max": 1 },
                "resin": { "value": 124, "nextAt": 1_791_000_300 },
            })
        );

        // `docs/leyline.d.ts` GiExploration: id-keyed objects.
        assert_eq!(
            json["gi_exploration"],
            serde_json::json!({
                "statues": { "1": { "level": 10, "oculi": 0 } },
                "offerings": { "1": 12 },
                "scenes": { "3": { "points": [7, 12], "areas": [1] } },
                "explore": { "1": 278 },
                "reputation": { "1": 8 },
            })
        );
        // `docs/leyline.d.ts` GiEndgame.
        assert_eq!(
            json["gi_endgame"],
            serde_json::json!({
                "theater": {
                    "season": 31, "difficulty": 129, "level": 5, "acts": 10,
                    "stars": 12, "maxStars": 12, "starredActs": [1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
                    "arcana": {"6": 1, "7": 2}
                },
                "stygian": { "records": [{
                    "season": 5269012, "difficulty": 6, "at": 1790972494, "coop": true,
                    "fights": [{
                        "time": 51, "done": true, "team": ["Alhaitham"],
                        "strike": { "value": 367183, "by": "Alhaitham" },
                        "damage": { "value": 15616746 },
                        "players": [
                            { "p": 1, "team": [{ "key": "Furina", "level": 100, "constellation": 6 }] },
                            { "p": 2, "team": [{ "key": "Alhaitham", "level": 90 }] }
                        ]
                    }],
                    "players": [
                        { "p": 1, "self": false, "picture": 1023, "nickname": "Lumine" },
                        { "p": 2, "self": true }
                    ]
                }] },
                "abyss": { "periods": [{
                    "season": 123, "floor": 12, "chamber": 3, "stars": 36,
                    "defeats": { "value": 111, "by": "Mavuika" },
                    "strike": { "value": 6424192, "by": "Mavuika" },
                    "skills": { "value": 85, "by": "YaeMiko" },
                    "bursts": { "value": 24, "by": "Columbina" },
                    "picked": [{ "key": "Mavuika", "times": 17 }]
                }] }
            })
        );
    }

    #[test]
    fn absent_achievements_and_timestamp_are_omitted_rather_than_null() {
        // `skip_serializing_if` matters: the backend tests
        // `Array.isArray(parsedData.gi_achievements)` and falls back to `[]`,
        // and feeds `parsedData.timestamp` to `resolveImportTimestamp`, which
        // maps a null to "now". An explicit `null` would work, but only by
        // accident -- keep the omission the tracker was written against.
        let good = Good {
            format: "GOOD".to_string(),
            version: 3,
            source: "Teyvat.me".to_string(),
            leyline: crate::LEYLINE_VERSION,
            characters: Vec::new(),
            artifacts: Vec::new(),
            weapons: Vec::new(),
            materials: HashMap::new(),
            gi_achievements: None,
            timestamp: None,
            gi_player: None,
            gi_achievement_times: None,
            gi_characters: None,
            gi_anecdotes: None,
            gi_capture: None,
            gi_tasks: None,
            gi_collections: None,
            gi_wardrobe: None,
            gi_achievement_progress: None,
            gi_achievement_counts: None,
            gi_events: None,
            gi_teapot: None,
            gi_miliastra: None,
            gi_exploration: None,
            gi_endgame: None,
            gi_chests: None,
            gi_objects: None,
            gi_off: None,
        };

        let json = serde_json::to_value(&good).expect("Good must serialize");
        let object = json.as_object().expect("expected a JSON object");
        assert!(!object.contains_key("gi_achievements"));
        assert!(!object.contains_key("timestamp"));
        assert!(!object.contains_key("gi_player"));
        assert!(!object.contains_key("gi_achievement_times"));
        assert!(!object.contains_key("gi_characters"));
        assert!(!object.contains_key("gi_anecdotes"));
        assert!(!object.contains_key("gi_capture"));
        assert!(!object.contains_key("gi_tasks"));
        assert!(!object.contains_key("gi_chests"));
        assert!(!object.contains_key("gi_objects"));
    }

    #[test]
    fn a_world_object_is_the_contracts_tuple() {
        let objects = full_good().gi_objects.unwrap();
        let json = serde_json::to_string(&objects).unwrap();
        assert_eq!(
            json,
            r#"{"seen":[[3,133309394,394001,70330331,-1234.5,88.25,2301.0,203,1700000100,1]]}"#
        );
        assert_eq!(serde_json::from_str::<GiObjects>(&json).unwrap(), objects);
        // A longer tuple is read by its first 10 numbers; a shorter one is
        // refused.
        let longer =
            r#"{"seen":[[3,133309394,394001,70330331,-1234.5,88.25,2301.0,203,1700000100,1,"x"]]}"#;
        assert_eq!(serde_json::from_str::<GiObjects>(longer).unwrap(), objects);
        let shorter =
            r#"{"seen":[[3,133309394,394001,70330331,-1234.5,88.25,2301.0,203,1700000100]]}"#;
        assert!(serde_json::from_str::<GiObjects>(shorter).is_err());
        // Nothing seen: no list.
        assert_eq!(serde_json::to_string(&GiObjects::default()).unwrap(), "{}");
    }

    #[test]
    fn unknown_account_values_are_omitted_rather_than_null() {
        let player = GiPlayer {
            ar: Some(60),
            ..Default::default()
        };
        assert_eq!(serde_json::to_string(&player).unwrap(), r#"{"ar":60}"#);

        let character = GiCharacter {
            obtained_at: Some(1_646_092_800),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&character).unwrap(),
            r#"{"obtainedAt":1646092800}"#
        );

        // A book with no reward read and no wish made, and a wish with no NPC.
        let book = GiAnecdotes {
            anecdotes: BTreeMap::from([(
                107_302,
                GiAnecdote {
                    state: 2,
                    finish_count: 0,
                },
            )]),
            unlocked_areas: vec![7],
            reward: None,
            wish: None,
        };
        assert_eq!(
            serde_json::to_string(&book).unwrap(),
            r#"{"anecdotes":{"107302":{"state":2,"finishCount":0}},"unlockedAreas":[7]}"#
        );
        let wish = GiAnecdoteWish {
            npc_id: None,
            last_wish_time: 1_791_000_000,
        };
        assert_eq!(
            serde_json::to_string(&wish).unwrap(),
            r#"{"lastWishTime":1791000000}"#
        );
    }
}
