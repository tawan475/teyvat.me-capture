// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! GOOD-X delta: the changes live sync sends between two snapshots.
//!
//! A wire contract with the tracker (`packages/shared/src/live/delta.ts`
//! there, which holds the path table; plan `docs/plans/live-sync.md` §5.2 and
//! §13). The fixture `tests/fixtures/good-x-delta.json` is the same file in
//! both repos and pins the shape: fields and path kinds are only appended.
//!
//! The journal is a diff of two exports, not a translation of each packet:
//! [`Keyed::of`] flattens an export into one value per GOOD path, and
//! [`diff`] compares two of those. Items are keyed by the game's guid
//! (`gi_guid`), so a levelled artifact is a field `set`, not a delete and an
//! add. An item without a guid never appears in a batch; the next snapshot
//! carries it.

use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::good::Good;

pub const DELTA_FORMAT: &str = "GOOD-X-delta";
/// At most this many changes per batch; anything bigger is a snapshot.
pub const MAX_CHANGES: usize = 2_000;
/// At most this many bytes of JSON per batch.
pub const MAX_BYTES: usize = 512 * 1024;
/// The shape the keyed state gives a GOOD (which paths exist): bumped
/// whenever that changes, because a journal keyed by another layout cannot
/// be diffed against this one (every path the new layout adds would read as
/// a change). 1: up to 1.17.24; 2: parent quests one by one (`quests.<id>`).
pub const LAYOUT: u32 = 2;
/// The top-level sections (`path[0]`) each layout added, oldest first. A
/// journal keyed by an older layout has no entries under them, so a hand-over
/// seeds them from the first export instead of reading them as changes
/// ([`Keyed::seed_sections_added_after`]); everything the older layout keyed
/// keeps diffing. A layout that reshapes existing paths cannot be listed
/// here: it is left to the diff (and the whole-snapshot rule).
pub const LAYOUT_ADDED: &[(u32, &str)] = &[(2, "quests")];

/// A GOOD path: every part a string (contract v1).
pub type Path = Vec<String>;

/// One change, serialised as a JSON array:
/// `["set", path, value]`, `["add", path, item]`, `["del", path]` or
/// `["del", path, hint]`. Always an absolute value.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Set(Path, Value),
    Add(Path, Value),
    Del(Path, Option<Value>),
}

impl Change {
    pub fn path(&self) -> &Path {
        match self {
            Self::Set(path, _) | Self::Add(path, _) | Self::Del(path, _) => path,
        }
    }
}

impl Serialize for Change {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (op, path, value) = match self {
            Self::Set(path, value) => ("set", path, Some(value)),
            Self::Add(path, value) => ("add", path, Some(value)),
            Self::Del(path, hint) => ("del", path, hint.as_ref()),
        };
        let mut seq = serializer.serialize_seq(Some(if value.is_some() { 3 } else { 2 }))?;
        seq.serialize_element(op)?;
        seq.serialize_element(path)?;
        if let Some(value) = value {
            seq.serialize_element(value)?;
        }
        seq.end()
    }
}

impl<'de> Deserialize<'de> for Change {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let parts = Vec::<Value>::deserialize(deserializer)?;
        let op = parts.first().and_then(Value::as_str).unwrap_or_default();
        let path: Path = match parts.get(1) {
            Some(Value::Array(path)) => path
                .iter()
                .map(|part| match part {
                    Value::String(text) => Ok(text.clone()),
                    Value::Number(number) => Ok(number.to_string()),
                    _ => Err(D::Error::custom("a path part is a string or a number")),
                })
                .collect::<Result<_, _>>()?,
            _ => return Err(D::Error::custom("a change needs a path")),
        };
        let value = parts.get(2).cloned();
        match (op, value) {
            ("set", Some(value)) if parts.len() == 3 => Ok(Self::Set(path, value)),
            ("add", Some(value)) if parts.len() == 3 => Ok(Self::Add(path, value)),
            ("del", hint) if parts.len() <= 3 => Ok(Self::Del(path, hint)),
            _ => Err(D::Error::custom(format!("not a change: {op}"))),
        }
    }
}

/// The whole account's chart figures, counted like the tracker's snapshot
/// summary (plan §13).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sum {
    pub characters: u64,
    pub weapons: u64,
    pub artifacts: u64,
    /// Keys in `materials`.
    pub materials: u64,
    pub mora: u64,
    pub primogem: u64,
    /// Unlocked, unequipped 3★ artifacts.
    pub artifact3: u64,
    /// Unlocked, unequipped 4★ artifacts.
    pub artifact4: u64,
}

impl Sum {
    pub fn of(good: &Good) -> Self {
        let spare = |rarity: u32| {
            good.artifacts
                .iter()
                .filter(|a| a.rarity == rarity && !a.lock && a.location.is_empty())
                .count() as u64
        };
        Self {
            characters: good.characters.len() as u64,
            weapons: good.weapons.len() as u64,
            artifacts: good.artifacts.len() as u64,
            materials: good.materials.len() as u64,
            mora: good.materials.get("Mora").copied().unwrap_or(0).into(),
            primogem: good.materials.get("Primogem").copied().unwrap_or(0).into(),
            artifact3: spare(3),
            artifact4: spare(4),
        }
    }
}

/// One batch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GoodDelta {
    pub format: String,
    pub v: u8,
    pub uid: u32,
    /// Teyvat.me's id of this game login (`gi_capture.session`).
    pub session: String,
    /// 1, 2, 3 … within the journal of `base`.
    pub seq: u64,
    /// The `live.base` the journal's snapshot was answered with.
    pub base: String,
    /// Unix ms when the batch was built.
    pub at: u64,
    pub changes: Vec<Change>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub sum: Option<Sum>,
    /// The last batch of its journal: the game login it follows ended
    /// (`"end": true`). Sent only to a tracker whose answers carry
    /// `upload.finalBatch`, in place of the logout snapshot; written only
    /// when true.
    #[serde(skip_serializing_if = "is_not_true", default)]
    pub end: Option<bool>,
}

fn is_not_true(end: &Option<bool>) -> bool {
    *end != Some(true)
}

impl GoodDelta {
    pub fn new(uid: u32, session: &str, seq: u64, base: &str, at: u64) -> Self {
        Self {
            format: DELTA_FORMAT.to_string(),
            v: 1,
            uid,
            session: session.to_string(),
            seq,
            base: base.to_string(),
            at,
            changes: Vec::new(),
            sum: None,
            end: None,
        }
    }
}

/// An export flattened into one value per GOOD path, plus what a delete may
/// need to say about an item that is gone (`hints`: a weapon's rarity, which
/// GOOD's weapon object does not carry).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keyed {
    pub entries: BTreeMap<Path, Value>,
    pub(crate) hints: BTreeMap<Path, Value>,
    /// The same export's parts no batch carries, fingerprinted
    /// ([`Unbatched::of`]); empty for a keyed state not made by
    /// [`Keyed::of`].
    pub unbatched: Unbatched,
}

/// The top-level keys of an export the journal keys ([`Keyed::read`]): every
/// change to them goes in a batch.
const KEYED_PARTS: &[&str] = &[
    "materials",
    "characters",
    "gi_player",
    "gi_characters",
    "gi_achievements",
    "gi_achievement_times",
    "gi_anecdotes",
    "gi_tasks",
];

/// The top-level keys no fingerprint counts: the export's own labels and
/// clock, the parts the tracker drops (`gi_events`, `gi_miliastra`), the
/// endgame parts, which the attach carries, and `gi_chests`, which rides on
/// the snapshots that happen anyway (live sync's `note_chests_change` keeps
/// a logout snapshot that holds its news).
const NOT_COUNTED: &[&str] = &[
    "format",
    "version",
    "source",
    "leyline",
    "timestamp",
    "gi_capture",
    "gi_off",
    "gi_events",
    "gi_miliastra",
    "gi_endgame",
    "gi_chests",
];

/// The `gi_player` members the tracker applies from a batch besides numbers
/// (its `PLAYER_TEXTS` and `PLAYER_GROUPS`); any other member that is not a
/// number (`gameData`) it drops from a batch.
const PLAYER_BATCHED: &[&str] = &["nickname", "signature", "profilePicture", "birthday"];

/// Fingerprints of an export's parts that no batch carries, by top-level
/// key: what a final batch would leave behind
/// (`crate::live::LiveSync::tick`). `gi_achievement_progress`,
/// `gi_achievement_counts`,
/// `gi_exploration`, `gi_teapot`, `gi_collections` without its quests (and
/// with `monstersSeen` as its length, all the tracker keeps), `gi_wardrobe`
/// without the teams, the `gi_player` members a batch cannot set (each as
/// `gi_player.<member>`: `gameData`, see [`PLAYER_BATCHED`]), artifacts and
/// weapons without a `gi_guid`, and any
/// key not listed in [`KEYED_PARTS`] or [`NOT_COUNTED`] (a future key is
/// unbatched until a layout keys it). A part absent or empty has no entry.
///
/// Stable across processes (FNV-1a over a canonical form, object keys
/// sorted): a hand-over carries the base's fingerprints to the next run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Unbatched(pub BTreeMap<String, u64>);

impl Unbatched {
    /// The fingerprints of `good`, an export as its upload reads
    /// ([`as_uploaded`]). Hashed as it is walked: nothing is copied.
    pub fn of(good: &Value) -> Self {
        let mut out = BTreeMap::new();
        for (key, value) in good.as_object().into_iter().flatten() {
            let key_str = key.as_str();
            if key_str == "gi_player" {
                // Keyed, but a batch's `gi_player.<field>` is applied only as
                // a number or as one of PLAYER_BATCHED: the rest (`gameData`)
                // only a snapshot stores.
                for (field, member) in value.as_object().into_iter().flatten() {
                    if member.is_number() || PLAYER_BATCHED.contains(&field.as_str()) {
                        continue;
                    }
                    let mut hash = Fnv::new();
                    hash.value(member);
                    out.insert(format!("gi_player.{field}"), hash.0);
                }
                continue;
            }
            if KEYED_PARTS.contains(&key_str) || NOT_COUNTED.contains(&key_str) {
                continue;
            }
            let mut hash = Fnv::new();
            let any = match key_str {
                "artifacts" | "weapons" => {
                    // Without a guid an item has no identity: the set of them.
                    let mut items: Vec<u64> = value
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|item| item.get("gi_guid").is_none_or(|guid| !guid.is_string()))
                        .map(|item| {
                            let mut item_hash = Fnv::new();
                            item_hash.value(item);
                            item_hash.0
                        })
                        .collect();
                    items.sort_unstable();
                    for item in &items {
                        hash.bytes(&item.to_le_bytes());
                    }
                    !items.is_empty()
                }
                "gi_collections" => hash.object_except(value, &["quests"], Some("monstersSeen")),
                "gi_wardrobe" => {
                    hash.object_except(value, &["teams", "currentTeam", "namecards"], None)
                }
                _ => {
                    hash.value(value);
                    !value.is_null() && value.as_object().is_none_or(|map| !map.is_empty())
                }
            };
            if any {
                out.insert(key.clone(), hash.0);
            }
        }
        Self(out)
    }

    /// The parts whose fingerprint is not `base`'s (a part on one side
    /// only included), by key.
    pub fn changed_since(&self, base: &Unbatched) -> Vec<String> {
        let mut keys: Vec<&String> = self.0.keys().chain(base.0.keys()).collect();
        keys.sort();
        keys.dedup();
        keys.into_iter()
            .filter(|key| self.0.get(*key) != base.0.get(*key))
            .cloned()
            .collect()
    }
}

/// 64-bit FNV-1a over a JSON value's canonical form (object keys sorted,
/// every string and container length-prefixed, numbers by their exact
/// bits): fixed, so a fingerprint means the same in every process.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn tag(&mut self, tag: u8, len: usize) {
        self.bytes(&[tag]);
        self.bytes(&(len as u64).to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        self.tag(b's', text.len());
        self.bytes(text.as_bytes());
    }

    fn value(&mut self, value: &Value) {
        match value {
            Value::Null => self.tag(b'n', 0),
            Value::Bool(flag) => self.tag(b'b', usize::from(*flag)),
            Value::Number(number) => {
                if let Some(whole) = number.as_u64() {
                    self.tag(b'u', 8);
                    self.bytes(&whole.to_le_bytes());
                } else if let Some(whole) = number.as_i64() {
                    self.tag(b'i', 8);
                    self.bytes(&whole.to_le_bytes());
                } else {
                    self.tag(b'f', 8);
                    self.bytes(&number.as_f64().unwrap_or_default().to_bits().to_le_bytes());
                }
            }
            Value::String(text) => self.text(text),
            Value::Array(items) => {
                self.tag(b'a', items.len());
                for item in items {
                    self.value(item);
                }
            }
            Value::Object(_) => {
                self.object_except(value, &[], None);
            }
        }
    }

    /// An object without the members named in `skip`, the member `as_len`
    /// (an array) counted by its length only. Whether any member was left.
    fn object_except(&mut self, value: &Value, skip: &[&str], as_len: Option<&str>) -> bool {
        let Some(map) = value.as_object() else {
            self.value(value);
            return !value.is_null();
        };
        let mut keys: Vec<&String> = map
            .keys()
            .filter(|key| !skip.contains(&key.as_str()))
            .collect();
        keys.sort();
        self.tag(b'o', keys.len());
        for key in &keys {
            self.text(key);
            let member = &map[key.as_str()];
            if as_len == Some(key.as_str()) {
                let len = member.as_array().map_or(0, Vec::len);
                self.tag(b'#', len);
            } else {
                self.value(member);
            }
        }
        !keys.is_empty()
    }
}

impl Keyed {
    /// Copy from `current` every entry and hint under a section that a layout
    /// after `layout` (up to [`LAYOUT`]) added. The number of entries copied.
    pub fn seed_sections_added_after(&mut self, layout: u32, current: &Keyed) -> usize {
        let sections: Vec<&str> = LAYOUT_ADDED
            .iter()
            .filter(|(added, _)| *added > layout && *added <= LAYOUT)
            .map(|(_, section)| *section)
            .collect();
        if sections.is_empty() {
            return 0;
        }
        let added = |path: &Path| {
            path.first()
                .is_some_and(|root| sections.contains(&root.as_str()))
        };
        let mut count = 0;
        for (path, value) in &current.entries {
            if added(path) {
                self.entries.insert(path.clone(), value.clone());
                count += 1;
            }
        }
        for (path, value) in &current.hints {
            if added(path) {
                self.hints.insert(path.clone(), value.clone());
            }
        }
        count
    }
}

fn path(parts: &[&str]) -> Path {
    parts.iter().map(|part| (*part).to_string()).collect()
}

/// Paths whose value is a whole item: `add` / `del` and field changes.
fn is_item(path: &Path) -> bool {
    path.len() == 2 && matches!(path[0].as_str(), "artifacts" | "weapons" | "characters")
}

impl Keyed {
    /// `good` flattened. `weapon_rarity` says a weapon's rarity by its guid
    /// (the del hint). The values are read back from the export's own JSON,
    /// so a number is exactly what a snapshot upload of `good` holds (an f32
    /// substat written as `3.9`, not as its f64 widening).
    pub fn of(good: &Good, weapon_rarity: impl Fn(&str) -> Option<u32>) -> Self {
        let mut keyed = Self::default();
        let uploaded = as_uploaded(good);
        keyed.read(&uploaded, &weapon_rarity);
        keyed.unbatched = Unbatched::of(&uploaded);
        keyed
    }

    fn read(&mut self, good: &Value, weapon_rarity: &dyn Fn(&str) -> Option<u32>) {
        let entries = &mut self.entries;
        if let Some(materials) = good.get("materials").and_then(Value::as_object) {
            for (key, count) in materials {
                entries.insert(path(&["materials", key]), count.clone());
            }
        }
        for character in good["characters"].as_array().into_iter().flatten() {
            if let Some(key) = character.get("key").and_then(Value::as_str) {
                entries.insert(path(&["characters", key]), character.clone());
            }
        }
        for kind in ["artifacts", "weapons"] {
            for item in good[kind].as_array().into_iter().flatten() {
                let Some(mut item) = item.as_object().cloned() else {
                    continue;
                };
                let Some(Value::String(guid)) = item.remove("gi_guid") else {
                    continue;
                };
                let at = path(&[kind, &guid]);
                if kind == "weapons"
                    && let Some(rarity) = weapon_rarity(&guid)
                {
                    self.hints.insert(at.clone(), json!({ "rarity": rarity }));
                }
                entries.insert(at, Value::Object(item));
            }
        }
        if let Some(player) = good.get("gi_player").and_then(Value::as_object) {
            for (field, value) in player {
                entries.insert(path(&["gi_player", field]), value.clone());
            }
        }
        if let Some(extras) = good.get("gi_characters").and_then(Value::as_object) {
            for (key, extra) in extras {
                for (field, value) in extra.as_object().into_iter().flatten() {
                    entries.insert(path(&["gi_characters", key, field]), value.clone());
                }
            }
        }
        let times = good.get("gi_achievement_times").and_then(Value::as_object);
        for id in good["gi_achievements"].as_array().into_iter().flatten() {
            let id = id.to_string();
            let time = times
                .and_then(|times| times.get(&id))
                .cloned()
                .unwrap_or(json!(0));
            entries.insert(path(&["achievements", &id]), time);
        }
        if let Some(book) = good.get("gi_anecdotes").and_then(Value::as_object) {
            for (id, entry) in book
                .get("anecdotes")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                entries.insert(path(&["anecdotes", id]), entry.clone());
            }
            for field in ["unlockedAreas", "reward", "wish"] {
                if let Some(value) = book.get(field) {
                    entries.insert(path(&["gi_anecdotes", field]), value.clone());
                }
            }
        }
        // Each part of the routine whole (each message is the whole state of
        // its part): the resin clock since 1.12.0, the rest since 1.16.0
        // (commissions, expeditions, realm currency, resin spent… move
        // within a session too). Trackers before that ignore all but resin.
        if let Some(tasks) = good.get("gi_tasks").and_then(Value::as_object) {
            for (part, value) in tasks {
                entries.insert(path(&["gi_tasks", part]), value.clone());
            }
        }
        // The saved teams whole and the team in use (1.17.1): the parts of
        // the wardrobe that move within a session. The owned namecards whole
        // too (1.18.7): the game sends them only when the picker is opened,
        // mid-session, so a snapshot alone would hold them until logout.
        if let Some(wardrobe) = good.get("gi_wardrobe").and_then(Value::as_object) {
            for part in ["teams", "currentTeam", "namecards"] {
                if let Some(value) = wardrobe.get(part) {
                    entries.insert(path(&["gi_wardrobe", part]), value.clone());
                }
            }
        }
        // Parent quests one by one (1.17.25): 1 = finished, 0 = accepted and
        // not finished. A finish mid-session is one `set`, so the tracker's
        // World Quests list moves with the batch, not the next snapshot.
        if let Some(quests) = good.get("gi_collections").and_then(|c| c.get("quests")) {
            for (list, state) in [("active", 0), ("finished", 1)] {
                for id in quests
                    .get(list)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    entries.insert(path(&["quests", &id.to_string()]), json!(state));
                }
            }
        }
    }

    fn hint(&self, at: &Path, value: &Value) -> Option<Value> {
        match at[0].as_str() {
            "artifacts" => value
                .get("rarity")
                .map(|rarity| json!({ "rarity": rarity })),
            "weapons" => self.hints.get(at).cloned(),
            _ => None,
        }
    }
}

/// `good` as its upload's JSON reads: an f32 substat as the `3.9` the
/// upload writes, not the `3.9000000953674316` `serde_json::to_value` would
/// widen it to.
pub fn as_uploaded(good: &Good) -> Value {
    // As the upload writes it: a GOOD section that is not shared is left out.
    let json = good.upload_json().expect("a Good always serialises");
    serde_json::from_str(&json).expect("its own JSON parses")
}

/// What changed from `old` to `new`: `add` for a new item, field `set`s for a
/// changed one, `del` (with the rarity hint) for one that is gone, `set` /
/// `del` for every other path. Deterministic: in path order, deletes last.
pub fn diff(old: &Keyed, new: &Keyed) -> Vec<Change> {
    let mut out = Vec::new();
    for (at, value) in &new.entries {
        match old.entries.get(at) {
            None if is_item(at) => out.push(Change::Add(at.clone(), value.clone())),
            None => out.push(Change::Set(at.clone(), value.clone())),
            Some(previous) if previous != value => {
                if is_item(at) {
                    out.extend(item_field_changes(at, previous, value));
                } else {
                    out.push(Change::Set(at.clone(), value.clone()));
                }
            }
            Some(_) => {}
        }
    }
    for (at, value) in &old.entries {
        if !new.entries.contains_key(at) {
            let hint = if is_item(at) {
                old.hint(at, value)
            } else {
                None
            };
            out.push(Change::Del(at.clone(), hint));
        }
    }
    out
}

const CHARACTER_FIELDS: [&str; 3] = ["level", "ascension", "constellation"];
const TALENTS: [&str; 3] = ["auto", "skill", "burst"];

/// A changed item as field changes; a character that changed anywhere the
/// contract has no field path for is added again whole.
fn item_field_changes(at: &Path, old: &Value, new: &Value) -> Vec<Change> {
    let (Some(old), Some(new)) = (old.as_object(), new.as_object()) else {
        return vec![Change::Add(at.clone(), new.clone())];
    };
    let field = |name: &str| {
        let mut path = at.clone();
        path.push(name.to_string());
        path
    };
    let mut out = Vec::new();
    if at[0] == "characters" {
        let empty = Map::new();
        let old_talent = old
            .get("talent")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let new_talent = new
            .get("talent")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let other_change = new.keys().chain(old.keys()).any(|key| {
            !CHARACTER_FIELDS.contains(&key.as_str())
                && key != "talent"
                && old.get(key) != new.get(key)
        }) || new_talent.keys().chain(old_talent.keys()).any(|key| {
            !TALENTS.contains(&key.as_str()) && old_talent.get(key) != new_talent.get(key)
        }) || CHARACTER_FIELDS
            .iter()
            .any(|name| new.get(*name).is_none_or(|value| !value.is_number()))
            || TALENTS
                .iter()
                .any(|name| new_talent.get(*name).is_none_or(|value| !value.is_number()));
        if other_change {
            return vec![Change::Add(at.clone(), Value::Object(new.clone()))];
        }
        for name in CHARACTER_FIELDS {
            if old.get(name) != new.get(name) {
                out.push(Change::Set(field(name), new[name].clone()));
            }
        }
        for name in TALENTS {
            if old_talent.get(name) != new_talent.get(name) {
                let mut path = field("talent");
                path.push(name.to_string());
                out.push(Change::Set(path, new_talent[name].clone()));
            }
        }
        return out;
    }
    for (name, value) in new {
        if old.get(name) != Some(value) {
            out.push(Change::Set(field(name), value.clone()));
        }
    }
    for name in old.keys() {
        if !new.contains_key(name) {
            out.push(Change::Del(field(name), None));
        }
    }
    out
}

/// Whether a batch holds an "important" change (plan §4.3): a character's
/// level, ascension, talent, constellation or a new character; a weapon's
/// level, ascension or refinement; an artifact's level; a new 5★ item. Also
/// the owned namecards (1.18.7): the player opened the picker to see them.
pub fn is_important(changes: &[Change], new: &Keyed) -> bool {
    changes.iter().any(|change| {
        let at = change.path();
        match (change, at[0].as_str(), at.get(2).map(String::as_str)) {
            (Change::Del(..), ..) => false,
            (_, "characters", _) => true,
            (Change::Set(..), "gi_wardrobe", _) if at.get(1).is_some_and(|p| p == "namecards") => {
                true
            }
            (Change::Set(..), "weapons", Some("level" | "ascension" | "refinement")) => true,
            (Change::Set(..), "artifacts", Some("level")) => true,
            (Change::Add(_, item), "artifacts", None) => item["rarity"] == json!(5),
            (Change::Add(..), "weapons", None) => new
                .hints
                .get(at)
                .is_some_and(|hint| hint["rarity"] == json!(5)),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/good-x-delta.json");

    fn fixture() -> Value {
        serde_json::from_str(FIXTURE).unwrap()
    }

    /// Every number as an f64, so `14.0` and `14` compare equal.
    fn numeric(value: &Value) -> Value {
        match value {
            Value::Number(number) => json!(number.as_f64().unwrap()),
            Value::Array(items) => Value::Array(items.iter().map(numeric).collect()),
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| (key.clone(), numeric(value)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn sorted(changes: &[Change]) -> Vec<String> {
        let mut out: Vec<String> = changes
            .iter()
            .map(|change| numeric(&serde_json::to_value(change).unwrap()).to_string())
            .collect();
        out.sort();
        out
    }

    fn rarity_of(good: &Value) -> impl Fn(&str) -> Option<u32> {
        // The fixture's weapons: the rarity GOOD leaves out, by key.
        let rarities: BTreeMap<String, u32> = good["weapons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                let rarity = match w["key"].as_str().unwrap() {
                    "DullBlade" => 1,
                    _ => 5,
                };
                (w["gi_guid"].as_str().unwrap().to_string(), rarity)
            })
            .collect();
        move |guid| rarities.get(guid).copied()
    }

    #[test]
    fn the_contract_fixture_diffs_to_its_own_changes() {
        let fixture = fixture();
        let base: Good = serde_json::from_value(fixture["base"].clone()).unwrap();
        let result: Good = serde_json::from_value(fixture["result"].clone()).unwrap();
        let old = Keyed::of(&base, rarity_of(&fixture["base"]));
        let new = Keyed::of(&result, rarity_of(&fixture["result"]));
        let delta: GoodDelta = serde_json::from_value(fixture["delta"].clone()).unwrap();
        assert_eq!(sorted(&diff(&old, &new)), sorted(&delta.changes));
        assert_eq!(Some(Sum::of(&result)), delta.sum);
    }

    #[test]
    fn the_contract_fixture_round_trips() {
        let fixture = fixture();
        let delta: GoodDelta = serde_json::from_value(fixture["delta"].clone()).unwrap();
        assert_eq!(delta.format, DELTA_FORMAT);
        assert_eq!(
            numeric(&serde_json::to_value(&delta).unwrap()),
            numeric(&fixture["delta"])
        );
    }

    #[test]
    fn a_change_is_a_tuple() {
        let set = Change::Set(path(&["materials", "Mora"]), json!(5));
        assert_eq!(
            serde_json::to_string(&set).unwrap(),
            r#"["set",["materials","Mora"],5]"#
        );
        let del = Change::Del(path(&["materials", "Mora"]), None);
        assert_eq!(
            serde_json::to_string(&del).unwrap(),
            r#"["del",["materials","Mora"]]"#
        );
        let back: Change = serde_json::from_str(r#"["del",["weapons",12],{"rarity":3}]"#).unwrap();
        assert_eq!(
            back,
            Change::Del(path(&["weapons", "12"]), Some(json!({ "rarity": 3 })))
        );
        assert!(serde_json::from_str::<Change>(r#"["put",["a"],1]"#).is_err());
        assert!(serde_json::from_str::<Change>(r#"["set",["a"]]"#).is_err());
    }

    fn keyed(value: Value) -> Keyed {
        let mut keyed = Keyed::default();
        keyed.read(&value, &|_| Some(4));
        keyed
    }

    fn good(extra: Value) -> Value {
        let mut base = json!({
            "format": "GOOD", "version": 3, "source": "Teyvat.me",
            "characters": [], "artifacts": [], "weapons": [], "materials": {}
        });
        for (key, value) in extra.as_object().unwrap() {
            base[key] = value.clone();
        }
        base
    }

    fn artifact(guid: &str, level: u32, location: &str, lock: bool) -> Value {
        json!({
            "setKey": "GoldenTroupe", "slotKey": "plume", "level": level, "rarity": 5,
            "mainStatKey": "atk", "location": location, "lock": lock,
            "substats": [{ "key": "critRate_", "value": 3.9, "initialValue": 3.9 }],
            "totalRolls": 4, "astralMark": false, "elixirCrafted": false,
            "unactivatedSubstats": [], "gi_guid": guid
        })
    }

    #[test]
    fn a_material_count_is_a_set_and_a_vanished_one_a_del() {
        let old = keyed(good(json!({ "materials": { "Mora": 10, "HerosWit": 3 } })));
        let new = keyed(good(json!({ "materials": { "Mora": 12, "Fish": 1 } })));
        assert_eq!(
            diff(&old, &new),
            vec![
                Change::Set(path(&["materials", "Fish"]), json!(1)),
                Change::Set(path(&["materials", "Mora"]), json!(12)),
                Change::Del(path(&["materials", "HerosWit"]), None),
            ]
        );
    }

    #[test]
    fn a_character_level_up_and_talent_are_field_sets() {
        let character = |level: u32, burst: u32| {
            json!({ "key": "Furina", "level": level, "constellation": 0, "ascension": 6,
                    "talent": { "auto": 1, "skill": 9, "burst": burst } })
        };
        let old = keyed(good(json!({ "characters": [character(80, 8)] })));
        let new = keyed(good(json!({ "characters": [character(90, 9)] })));
        assert_eq!(
            diff(&old, &new),
            vec![
                Change::Set(path(&["characters", "Furina", "level"]), json!(90)),
                Change::Set(path(&["characters", "Furina", "talent", "burst"]), json!(9)),
            ]
        );
        assert!(is_important(&diff(&old, &new), &new));
    }

    #[test]
    fn a_new_character_is_added_whole() {
        let nahida = json!({ "key": "Nahida", "level": 1, "constellation": 0, "ascension": 0,
                             "talent": { "auto": 1, "skill": 1, "burst": 1 } });
        let old = keyed(good(json!({})));
        let new = keyed(good(json!({ "characters": [nahida.clone()] })));
        assert_eq!(
            diff(&old, &new),
            vec![Change::Add(path(&["characters", "Nahida"]), nahida)]
        );
    }

    #[test]
    fn an_artifact_changes_field_by_field_and_never_as_del_plus_add() {
        let old = keyed(good(json!({ "artifacts": [artifact("7", 16, "", false)] })));
        let new = keyed(good(
            json!({ "artifacts": [artifact("7", 20, "Furina", true)] }),
        ));
        assert_eq!(
            diff(&old, &new),
            vec![
                Change::Set(path(&["artifacts", "7", "level"]), json!(20)),
                Change::Set(path(&["artifacts", "7", "location"]), json!("Furina")),
                Change::Set(path(&["artifacts", "7", "lock"]), json!(true)),
            ]
        );
    }

    #[test]
    fn items_come_and_go_with_a_rarity_hint() {
        let weapon = json!({ "key": "DullBlade", "level": 1, "ascension": 0, "refinement": 1,
                             "location": "", "lock": false, "gi_guid": "9" });
        let old = keyed(good(
            json!({ "artifacts": [artifact("7", 0, "", false)], "weapons": [weapon] }),
        ));
        let new = keyed(good(json!({ "artifacts": [artifact("8", 0, "", false)] })));
        let changes = diff(&old, &new);
        assert_eq!(changes.len(), 3);
        assert!(matches!(&changes[0], Change::Add(at, _) if at == &path(&["artifacts", "8"])));
        assert_eq!(
            changes[1],
            Change::Del(path(&["artifacts", "7"]), Some(json!({ "rarity": 5 })))
        );
        assert_eq!(
            changes[2],
            Change::Del(path(&["weapons", "9"]), Some(json!({ "rarity": 4 })))
        );
        // A new 5★ is important; a delete never is.
        assert!(is_important(&changes, &new));
        assert!(!is_important(&changes[1..], &new));
    }

    #[test]
    fn items_without_a_guid_stay_out_of_the_journal() {
        let mut no_guid = artifact("7", 0, "", false);
        no_guid.as_object_mut().unwrap().remove("gi_guid");
        let old = keyed(good(json!({})));
        let new = keyed(good(json!({ "artifacts": [no_guid] })));
        assert!(diff(&old, &new).is_empty());
    }

    #[test]
    fn a_finished_achievement_is_its_time_or_zero() {
        let old = keyed(good(json!({ "gi_achievements": [81000] })));
        let new = keyed(good(json!({
            "gi_achievements": [81000, 81001, 81002],
            "gi_achievement_times": { "81001": 1_792_000_000 }
        })));
        assert_eq!(
            diff(&old, &new),
            vec![
                Change::Set(path(&["achievements", "81001"]), json!(1_792_000_000)),
                Change::Set(path(&["achievements", "81002"]), json!(0)),
            ]
        );
    }

    #[test]
    fn each_part_of_the_routine_goes_whole() {
        let old = keyed(good(json!({
            "gi_tasks": {
                "commissions": { "finished": 2, "total": 4 },
                "welkin": { "days": 30 }
            }
        })));
        let new = keyed(good(json!({
            "gi_tasks": {
                "commissions": { "finished": 4, "total": 4, "claimed": true },
                "resinSpent": { "value": 160, "day": 3, "at": 1_792_000_000 },
                "welkin": { "days": 30 }
            }
        })));
        assert_eq!(
            diff(&old, &new),
            vec![
                Change::Set(
                    path(&["gi_tasks", "commissions"]),
                    json!({ "finished": 4, "total": 4, "claimed": true })
                ),
                Change::Set(
                    path(&["gi_tasks", "resinSpent"]),
                    json!({ "value": 160, "day": 3, "at": 1_792_000_000 })
                ),
            ]
        );
        assert_eq!(
            diff(&new, &keyed(good(json!({})))),
            vec![
                Change::Del(path(&["gi_tasks", "commissions"]), None),
                Change::Del(path(&["gi_tasks", "resinSpent"]), None),
                Change::Del(path(&["gi_tasks", "welkin"]), None),
            ]
        );
    }

    #[test]
    fn teams_go_whole_and_the_rest_of_the_wardrobe_stays_out() {
        let wardrobe = |current: u32, second: &[&str]| {
            json!({
                "gi_wardrobe": {
                    "gliders": { "owned": [140_001], "worn": {} },
                    "teams": {
                        "1": { "name": "", "characters": ["HuTao"] },
                        "2": { "name": "", "characters": second }
                    },
                    "currentTeam": current
                }
            })
        };
        let old = keyed(good(wardrobe(1, &["HuTao"])));
        let new = keyed(good(wardrobe(2, &["Traveler", "HuTao"])));
        assert_eq!(
            diff(&old, &new),
            vec![
                Change::Set(path(&["gi_wardrobe", "currentTeam"]), json!(2)),
                Change::Set(
                    path(&["gi_wardrobe", "teams"]),
                    json!({
                        "1": { "name": "", "characters": ["HuTao"] },
                        "2": { "name": "", "characters": ["Traveler", "HuTao"] }
                    })
                ),
            ]
        );
    }

    #[test]
    fn owned_namecards_go_whole_and_at_once() {
        let wardrobe = |cards: Option<&[u32]>| {
            let mut value = json!({
                "gi_wardrobe": { "gliders": { "owned": [140_001], "worn": {} } }
            });
            if let Some(cards) = cards {
                value["gi_wardrobe"]["namecards"] = json!(cards);
            }
            keyed(good(value))
        };
        // The picker opened mid-session: the base had no list.
        let none = wardrobe(None);
        let first = wardrobe(Some(&[210_001, 210_002, 210_003]));
        let changes = diff(&none, &first);
        assert_eq!(
            changes,
            vec![Change::Set(
                path(&["gi_wardrobe", "namecards"]),
                json!([210_001, 210_002, 210_003])
            )]
        );
        assert!(is_important(&changes, &first));
        // The same list again is no change; one more card is the whole list.
        assert!(diff(&first, &wardrobe(Some(&[210_001, 210_002, 210_003]))).is_empty());
        let more = wardrobe(Some(&[210_001, 210_002, 210_003, 210_004]));
        assert_eq!(
            diff(&first, &more),
            vec![Change::Set(
                path(&["gi_wardrobe", "namecards"]),
                json!([210_001, 210_002, 210_003, 210_004])
            )]
        );
        // Teams moving stay an ordinary change.
        let team = [Change::Set(path(&["gi_wardrobe", "currentTeam"]), json!(2))];
        assert!(!is_important(&team, &more));
    }

    #[test]
    fn a_quest_goes_one_by_one_finished_or_accepted() {
        let quests = |finished: &[u32], active: &[u32]| json!({ "gi_collections": { "quests": { "finished": finished, "active": active } } });
        let old = keyed(good(quests(&[1001], &[1003])));
        let new = keyed(good(quests(&[1001, 1003], &[1004])));
        assert_eq!(
            diff(&old, &new),
            vec![
                Change::Set(path(&["quests", "1003"]), json!(1)),
                Change::Set(path(&["quests", "1004"]), json!(0)),
            ]
        );
        assert!(diff(&new, &new.clone()).is_empty());
    }

    #[test]
    fn the_diff_is_deterministic_and_empty_for_the_same_state() {
        let state = good(json!({
            "materials": { "Mora": 1, "Fish": 2, "Apple": 3 },
            "artifacts": [artifact("7", 0, "", false), artifact("8", 4, "", true)],
            "gi_player": { "uid": 812_345_678, "resin": 20 }
        }));
        assert!(diff(&keyed(state.clone()), &keyed(state.clone())).is_empty());
        let empty = keyed(good(json!({})));
        assert_eq!(
            diff(&empty, &keyed(state.clone())),
            diff(&empty, &keyed(state))
        );
    }

    /// A synthetic journal for the tracker's replay check, covering every
    /// path kind the recordings rarely hold: random edits of the fixture's
    /// base, a batch per step, a state every few steps. Run with
    /// `TEYVATME_SYNTHETIC_JOURNAL=<out.ndjson> cargo test -- --ignored
    /// synthetic_journal`, then check it like a `--replay-journal` file.
    #[test]
    #[ignore = "writes a file for the tracker's replay check"]
    fn synthetic_journal() {
        use std::io::Write;

        let out = std::env::var("TEYVATME_SYNTHETIC_JOURNAL").expect("set the output path");
        let mut file = std::fs::File::create(out).unwrap();
        let mut line = |value: Value| writeln!(file, "{value}").unwrap();
        let fixture = fixture();
        let mut good: Good = serde_json::from_value(fixture["base"].clone()).unwrap();
        let rarity = |_: &str| Some(4);
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        line(json!({ "type": "snapshot", "good": as_uploaded(&good) }));
        let mut acked = Keyed::of(&good, rarity);
        let mut guid = 3_488_998_120_056_948_000u64;
        let names = ["Furina", "Escoffier", "Nahida", "Mavuika"];
        let places = ["", "Furina", "Nahida"];
        for step in 1..=400u64 {
            for _ in 0..1 + next(6) {
                match next(12) {
                    0 => {
                        let key = format!("Thing{}", next(30));
                        good.materials.insert(key, next(1000) as u32 + 1);
                    }
                    1 => {
                        let key = format!("Thing{}", next(30));
                        good.materials.remove(&key);
                    }
                    2 if !good.artifacts.is_empty() => {
                        let at = next(good.artifacts.len() as u64) as usize;
                        let piece = &mut good.artifacts[at];
                        piece.level = (piece.level + 4).min(20);
                        piece.substats[0].value += 3.9;
                        piece.total_rolls += 1;
                    }
                    3 if !good.artifacts.is_empty() => {
                        let at = next(good.artifacts.len() as u64) as usize;
                        good.artifacts[at].lock ^= true;
                        good.artifacts[at].location = places[next(3) as usize].to_string();
                    }
                    4 => {
                        let mut piece = good.artifacts.first().cloned().unwrap_or_else(|| {
                            serde_json::from_value(fixture["base"]["artifacts"][0].clone()).unwrap()
                        });
                        guid += 1;
                        piece.gi_guid = Some(guid.to_string());
                        piece.level = 0;
                        piece.astral_mark = next(2) == 0;
                        good.artifacts.push(piece);
                    }
                    5 if good.artifacts.len() > 1 => {
                        let at = next(good.artifacts.len() as u64) as usize;
                        good.artifacts.remove(at);
                    }
                    6 if !good.weapons.is_empty() => {
                        let at = next(good.weapons.len() as u64) as usize;
                        good.weapons[at].refinement = 1 + next(5) as u32;
                        good.weapons[at].level = 1 + next(90) as u32;
                    }
                    7 => {
                        let key = names[next(4) as usize];
                        match good.characters.iter_mut().find(|c| c.key == key) {
                            Some(character) => {
                                character.level = 1 + next(90) as u32;
                                character.talent.burst = 1 + next(10) as u32;
                                character.constellation = next(7) as u32;
                            }
                            None => good.characters.push(crate::good::Character {
                                key: key.to_string(),
                                level: 1,
                                constellation: 0,
                                ascension: 0,
                                talent: crate::good::TalentLevel {
                                    auto: 1,
                                    skill: 1,
                                    burst: 1,
                                },
                            }),
                        }
                    }
                    8 => {
                        let id = 81_000 + next(40) as u32;
                        let ids = good.gi_achievements.get_or_insert_with(Vec::new);
                        if !ids.contains(&id) {
                            ids.push(id);
                            ids.sort_unstable();
                        }
                        if next(2) == 0 {
                            good.gi_achievement_times
                                .get_or_insert_with(BTreeMap::new)
                                .insert(id, 1_792_000_000 + step as u32);
                        }
                    }
                    9 => {
                        let book = good.gi_anecdotes.as_mut().unwrap();
                        let id = 100_000 + next(20) as u32;
                        let state = [0, 2, 3][next(3) as usize];
                        book.anecdotes.insert(
                            id,
                            crate::good::GiAnecdote {
                                state,
                                finish_count: next(3) as u32,
                            },
                        );
                        book.reward = Some(crate::good::GiAnecdoteReward {
                            index: 0,
                            progress: next(10) as u32,
                            target: 10,
                        });
                        if next(3) == 0 {
                            book.unlocked_areas.push(3 + next(5) as u32);
                            book.unlocked_areas.sort_unstable();
                            book.unlocked_areas.dedup();
                        }
                    }
                    10 => {
                        let player = good.gi_player.as_mut().unwrap();
                        player.resin = Some(next(200) as u32);
                        player.ar_exp = if next(4) == 0 {
                            None
                        } else {
                            Some(next(5000) as u32)
                        };
                    }
                    _ => {
                        let extras = good.gi_characters.get_or_insert_with(BTreeMap::new);
                        let key = names[next(2) as usize * 2].to_string();
                        if next(4) == 0 {
                            extras.remove(&key);
                        } else {
                            extras.entry(key).or_default().friendship = Some(1 + next(10) as u32);
                        }
                    }
                }
            }
            let now = Keyed::of(&good, rarity);
            let mut batch = GoodDelta::new(812_345_678, "SYNTHETIC0000001", step, "synth", step);
            batch.changes = diff(&acked, &now);
            batch.sum = Some(Sum::of(&good));
            line(json!({ "type": "batch", "delta": batch }));
            acked = now;
            if step % 25 == 0 {
                line(json!({ "type": "state", "good": as_uploaded(&good) }));
            }
        }
    }

    #[test]
    fn the_sum_counts_like_the_trackers_summary() {
        let fixture = fixture();
        let result: Good = serde_json::from_value(fixture["result"].clone()).unwrap();
        let sum = Sum::of(&result);
        assert_eq!(sum.mora, 48_211_930);
        assert_eq!(sum.materials, 4);
        let mut spare: Good = serde_json::from_value(fixture["base"].clone()).unwrap();
        // The 4★ flower is unlocked and unequipped.
        assert_eq!(Sum::of(&spare).artifact4, 1);
        spare.artifacts[1].lock = true;
        assert_eq!(Sum::of(&spare).artifact4, 0);
    }

    #[test]
    fn end_is_written_only_when_true() {
        let mut batch = GoodDelta::new(812_345_678, "s", 2, "k1", 1);
        let plain = serde_json::to_value(&batch).unwrap();
        assert!(plain.get("end").is_none());
        batch.end = Some(false);
        assert_eq!(serde_json::to_value(&batch).unwrap(), plain);
        batch.end = Some(true);
        let ended = serde_json::to_value(&batch).unwrap();
        assert_eq!(ended["end"], json!(true));
        let back: GoodDelta = serde_json::from_value(ended).unwrap();
        assert_eq!(back.end, Some(true));
        let back: GoodDelta = serde_json::from_value(plain).unwrap();
        assert_eq!(back.end, None);
    }

    /// An export with one of every kind of part (made-up values).
    fn unbatched_export() -> Value {
        good(json!({
            "artifacts": [
                artifact("17", 20, "", false),
                { "setKey": "GoldenTroupe", "slotKey": "sands", "level": 0, "rarity": 4,
                  "mainStatKey": "atk_", "location": "", "lock": false, "substats": [] },
            ],
            "weapons": [{ "key": "Dull Blade", "level": 1, "ascension": 0, "refinement": 1,
                          "location": "", "lock": false }],
            "gi_achievement_progress": { "84000": { "progress": 1, "total": 10 } },
            "gi_achievement_counts": { "84001": 7 },
            "gi_exploration": { "offerings": { "1": 2 } },
            "gi_teapot": { "comfort": { "1": { "mansion": 100, "blocks": [] } } },
            "gi_collections": { "recipes": { "1": 2 }, "monstersSeen": [5, 6, 7],
                                "quests": { "finished": [1] } },
            "gi_wardrobe": { "outfits": { "owned": [1], "worn": {} }, "teams": {}, "currentTeam": 1 },
            "gi_tasks": { "respawns": { "1": [2] } },
            "gi_events": { "1": { "schedule": 1001, "start": 0, "end": 9 } },
            "gi_miliastra": { "level": 3 },
            "gi_endgame": { "abyss": {} },
            "gi_capture": { "v": 1, "reason": "login", "session": "s", "world": 1,
                            "journal": { "seq": 0 } },
            "gi_off": [],
            "leyline": 2,
            "timestamp": 1_700_000_000_000u64,
            "gi_player": { "uid": 812_345_678, "nameCard": 210_001, "gameData": "abc",
                           "nickname": "Player", "signature": "",
                           "profilePicture": { "id": 1 }, "birthday": { "month": 1, "day": 2 } },
            "gi_someday": { "new": true },
        }))
    }

    #[test]
    fn the_unbatched_parts_are_the_ones_no_batch_carries() {
        let parts = Unbatched::of(&unbatched_export());
        assert_eq!(
            parts.0.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "artifacts",
                "gi_achievement_counts",
                "gi_achievement_progress",
                "gi_collections",
                "gi_exploration",
                "gi_player.gameData",
                "gi_someday",
                "gi_teapot",
                "gi_wardrobe",
                "weapons",
            ]
        );
        // Stable across processes and builds (a hand-over carries them to
        // the next run): a fixed value, whatever the map's key order.
        assert_eq!(parts.0["gi_teapot"], 1_880_435_777_474_078_639);
        let reordered: Value = serde_json::from_str(
            r#"{"format":"GOOD","gi_teapot":{"comfort":{"1":{"blocks":[],"mansion":100}}}}"#,
        )
        .unwrap();
        assert_eq!(
            Unbatched::of(&reordered).0["gi_teapot"],
            1_880_435_777_474_078_639
        );
        let json = serde_json::to_string(&parts).unwrap();
        assert_eq!(serde_json::from_str::<Unbatched>(&json).unwrap(), parts);
    }

    #[test]
    fn each_unbatched_part_counts_and_the_rest_do_not() {
        let base = unbatched_export();
        let fingerprints = Unbatched::of(&base);
        let changed = |edit: &dyn Fn(&mut Value)| {
            let mut now = base.clone();
            edit(&mut now);
            Unbatched::of(&now).changed_since(&fingerprints)
        };
        assert_eq!(changed(&|_| {}), Vec::<String>::new());
        for (part, edit) in [
            (
                "gi_achievement_progress",
                &(|v: &mut Value| v["gi_achievement_progress"]["84000"]["progress"] = json!(2))
                    as &dyn Fn(&mut Value),
            ),
            ("gi_achievement_counts", &|v: &mut Value| {
                v["gi_achievement_counts"]["84001"] = json!(8)
            }),
            ("gi_exploration", &|v: &mut Value| {
                v["gi_exploration"]["offerings"]["1"] = json!(3)
            }),
            ("gi_teapot", &|v: &mut Value| {
                v["gi_teapot"]["comfort"]["1"]["mansion"] = json!(200)
            }),
            ("gi_collections", &|v: &mut Value| {
                v["gi_collections"]["recipes"]["1"] = json!(3)
            }),
            ("gi_collections", &|v: &mut Value| {
                v["gi_collections"]["monstersSeen"] = json!([5, 6, 7, 8])
            }),
            ("gi_wardrobe", &|v: &mut Value| {
                v["gi_wardrobe"]["outfits"]["owned"] = json!([1, 2])
            }),
            ("artifacts", &|v: &mut Value| {
                v["artifacts"][1]["level"] = json!(4)
            }),
            ("weapons", &|v: &mut Value| {
                v["weapons"][0]["level"] = json!(20)
            }),
            ("gi_someday", &|v: &mut Value| {
                v["gi_someday"]["new"] = json!(false)
            }),
            ("gi_later", &|v: &mut Value| v["gi_later"] = json!(1)),
            // The tracker drops a batch's `gi_player.gameData`.
            ("gi_player.gameData", &|v: &mut Value| {
                v["gi_player"]["gameData"] = json!("def")
            }),
            ("gi_player.gameData", &|v: &mut Value| {
                v["gi_player"].as_object_mut().unwrap().remove("gameData");
            }),
            ("gi_player.someday", &|v: &mut Value| {
                v["gi_player"]["someday"] = json!("text")
            }),
            ("gi_teapot", &|v: &mut Value| {
                v.as_object_mut().unwrap().remove("gi_teapot");
            }),
        ] {
            assert_eq!(changed(edit), [part.to_string()], "{part}");
        }
        // What batches carry, what the tracker drops, the attach's part and
        // the export's labels: no fingerprint moves.
        for edit in [
            &(|v: &mut Value| v["artifacts"][0]["level"] = json!(16)) as &dyn Fn(&mut Value),
            &|v: &mut Value| v["gi_collections"]["monstersSeen"] = json!([1, 2, 3]),
            &|v: &mut Value| v["gi_collections"]["quests"]["finished"] = json!([1, 2]),
            &|v: &mut Value| v["gi_wardrobe"]["currentTeam"] = json!(2),
            &|v: &mut Value| {
                v["gi_wardrobe"]["teams"] = json!({ "1": { "name": "x", "characters": [] } })
            },
            &|v: &mut Value| v["gi_wardrobe"]["namecards"] = json!([210_001, 210_002, 210_003]),
            &|v: &mut Value| v["gi_tasks"]["respawns"] = json!({}),
            &|v: &mut Value| v["gi_events"]["1"]["end"] = json!(10),
            &|v: &mut Value| v["gi_miliastra"]["level"] = json!(4),
            &|v: &mut Value| v["gi_endgame"] = json!({ "theater": {} }),
            &|v: &mut Value| {
                v["gi_chests"] = json!({ "seen": [[3, 133_001_005, 5001, 1, 1.5, 2, 3, 0]] })
            },
            &|v: &mut Value| {
                v["gi_chests"]["opened"] =
                    json!([[3, 133_001_007, 7004, 1, 1, 2, 3, 1_796_000_000u64]])
            },
            &|v: &mut Value| v["gi_capture"]["reason"] = json!("logout"),
            &|v: &mut Value| v["timestamp"] = json!(1_800_000_000_000u64),
            &|v: &mut Value| v["gi_player"]["ar"] = json!(60),
            &|v: &mut Value| v["gi_player"]["nameCard"] = json!(210_002),
            &|v: &mut Value| v["gi_player"]["nickname"] = json!("Other"),
            &|v: &mut Value| v["gi_player"]["signature"] = json!("hi"),
            &|v: &mut Value| v["gi_player"]["profilePicture"]["id"] = json!(2),
            &|v: &mut Value| v["gi_player"]["birthday"]["day"] = json!(3),
            &|v: &mut Value| v["materials"]["Mora"] = json!(5),
        ] {
            assert_eq!(changed(edit), Vec::<String>::new());
        }
    }
}
