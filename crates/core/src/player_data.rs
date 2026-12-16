// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475
// Portions copyright (c) 2025 Erik Gilling and irminsul contributors
// See THIRD_PARTY_NOTICES.md.

use std::cell::Cell;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::RangeInclusive;

use anyhow::Result;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use teyvatme_game_data::{AnimeGameData, Property, SkillType};
pub use teyvatme_protocol::Achievement;
pub use teyvatme_protocol::r#gen::protos::{AvatarInfo, Item, PropValue};
use teyvatme_protocol::{
    ANECDOTE_AREA_IDS, ANECDOTE_IDS, AbyssPeriod, AnecdoteData, Bargains, BossList,
    CommissionProgress, DailyCommissions, EpitomizedPath, Expedition, HomeResources,
    MAX_ANECDOTE_FINISH_COUNT, MAX_ANECDOTE_STATE, MAX_ANECDOTES, RecordsMessage, ResinClock,
    ShopEntry, TransformerState, WeekResin,
};

use crate::good::{self, fake_uninitialized_4th_line};

mod avatar_change;
mod chests;
pub(crate) use chests::dotted_version;
pub use chests::{ChestNews, WORLD_SETTLE_SECS};
mod objects;
pub use objects::MAX_OBJECTS;
mod collections;

pub use collections::{CollectionPart, LoneList};
mod endgame;
mod exploration;

pub use exploration::ExplorationPart;

/// Player properties that are exported as GOOD `materials` entries.
///
/// GOOD has no place for arbitrary player properties, and the tracker backend
/// interns every distinct material key as a permanent dictionary row, so an
/// open ended `Property_<id>` fallback turned every false positive of the
/// property matcher into persistent junk. These five currencies are the ones
/// Genshin Optimizer and the tracker's catalog actually understand.
const EXPORTED_CURRENCY_PROPERTIES: [(u32, &str); 5] = [
    (10015, "Primogem"),
    (10016, "Mora"),
    (10020, "OriginalResin"),
    (10025, "GenesisCrystal"),
    (10042, "RealmCurrency"),
];

/// Sanity bound on a character level, deliberately far above the game's cap.
///
/// `prop_map` values are int64 on the wire; narrowing them with `as u32` turned
/// a negative into a huge level that sailed past `min_character_level`, so a
/// bound is needed. It must NOT be the game's actual cap: this was 1..=90, the
/// cap at the time it was written, and the game has since raised it — which
/// silently dropped every level 95 and 100 character from the export, the exact
/// characters a user most wants exported. A bound this loose still rejects 0 and
/// anything that came from a negative, which is all it was ever for, and cannot
/// go stale the next time miHoYo raises the cap.
const CHARACTER_LEVEL_RANGE: RangeInclusive<u32> = 1..=1_000;

/// Sanity bound on a character ascension ("break level").
///
/// Loose for the same reason as [`CHARACTER_LEVEL_RANGE`]: 0..=6 was the game's
/// cap when this was written, and pinning the check to a cap the game can raise
/// is what dropped real characters from the export. A raised level cap very
/// plausibly comes with another ascension phase.
const CHARACTER_ASCENSION_RANGE: RangeInclusive<u32> = 0..=100;

/// The two placeholder avatars ConstValueExcelConfigData names
/// `CONST_VALUE_TPS_AVATAR_CONFIG_ID_FEMALE` and `..._MALE`: both are called
/// "Traveler", carry a crossbow and an empty skill depot, and are not playable.
/// The tracker excludes the same two ids.
/// Share of item guids that must agree on a top half for it to be taken as
/// the account UID.
const UID_MAJORITY: f64 = 0.9;

/// With the characters' guids behind it, the share of item guids that is
/// enough: more than every other top half together.
const UID_BACKED_MAJORITY: f64 = 0.5;

/// The fewest characters whose guids, agreeing among themselves
/// ([`UID_MAJORITY`]), are enough to contradict the login's UID by
/// themselves ([`PlayerData::characters_uid`]).
const CHARACTERS_CONTRADICT_MIN: usize = 3;

/// [`PlayerData::resolved_uid`]'s answer.
struct ResolvedUid {
    uid: Option<u32>,
    /// `login`, `items`, or `withheld` (no UID although the login stated
    /// one); `None` with no UID at all.
    source: Option<&'static str>,
}

/// `AvatarInfo.avatar_type` of an owned character (0 none, 2 trial, 3 mirror).
const AVATAR_TYPE_FORMAL: u32 = 1;

const TPS_AVATAR_ID_FEMALE: u32 = 10000135;
const TPS_AVATAR_ID_MALE: u32 = 10000134;

/// Avatar ids that are never exported: the TPS placeholders.
///
/// `teyvatme-game-data` reads them from ConstValueExcelConfigData, whose `value`
/// column is obfuscated from 7.1 on (`CBOMLBFIPJM` at dump 792978e5), so both
/// lookups fail and the exclusion used to do nothing at all. The ids have not
/// moved -- that dump still lists 10000135 and 10000134 under those names -- so
/// they stand in for whichever lookup fails.
fn tps_avatar_ids(game_data: &AnimeGameData) -> [u32; 2] {
    [
        game_data
            .get_tps_avatar_id_female()
            .unwrap_or(TPS_AVATAR_ID_FEMALE),
        game_data
            .get_tps_avatar_id_male()
            .unwrap_or(TPS_AVATAR_ID_MALE),
    ]
}

/// Whether an achievement counts as done: `FINISHED` (2) or `REWARD_TAKEN` (3).
/// `gi_achievements` and `gi_achievement_times` both use this, so they agree.
fn achievement_completed(achievement: &Achievement) -> bool {
    achievement.status == 2 || achievement.status == 3
}

/// The ids `gi_achievement_counts` may name (its contract; the tracker drops
/// the whole key over one outside it).
const ACHIEVEMENT_COUNT_IDS: std::ops::RangeInclusive<u32> = 80_000..=99_999;

/// The most entries `gi_achievement_counts` holds (its contract).
const MAX_ACHIEVEMENT_COUNTS: usize = 5_000;

/// 2020-09-15 00:00:00 UTC, two weeks before the game launched: nothing was
/// finished or obtained before it.
const EARLIEST_PLAUSIBLE_TIME: u64 = 1_600_128_000;

/// How far past this machine's clock a game time may be: a day, for a clock
/// that runs behind the server's.
const CLOCK_SLACK_SECS: u64 = 86_400;

/// Whether `secs` (unix seconds) can be a real moment in the game's history,
/// given that it is now `now_secs`. These times come from fields matched by
/// shape or from field numbers carried over from older versions, so a value
/// outside the window means the field was misread.
fn plausible_time(secs: u64, now_secs: u64) -> bool {
    (EARLIEST_PLAUSIBLE_TIME..=now_secs.saturating_add(CLOCK_SLACK_SECS)).contains(&secs)
}

/// A real friendship level. Characters start at 1. The Traveler has no
/// friendship in game and is expected to fail this, which is one reason a field
/// is only distrusted when most characters fail it.
const FRIENDSHIP_RANGE: RangeInclusive<u32> = 1..=10;

/// Above any EXP a weapon or artifact can hold toward its next level (a 5★
/// weapon's 89 → 90 step is about 1.1 million), so a bigger value is misread.
const MAX_ITEM_EXP: u32 = 5_000_000;

/// Above any EXP a character can hold toward their next level (89 → 90 is
/// 683,525; the steps past 90 are not in the game data), and above any
/// friendship step (a level is at most a few tens of thousands).
const MAX_CHARACTER_EXP: u32 = 20_000_000;
const MAX_FRIENDSHIP_EXP: u32 = 1_000_000;

/// One Original Resin comes back every 8 minutes.
const RESIN_REGEN_SECS: u64 = 8 * 60;

/// How far the resin clock may miss that window: the capture's clock against
/// the server's. Tight, since a dozen other messages share its shape.
const RESIN_CLOCK_SLACK_SECS: u64 = 120;

/// `AvatarInfo.prop_map`: EXP toward the next level.
const PROP_CHARACTER_EXP: u32 = 1001;

/// How one `gi_characters` field fared across an export's characters.
#[derive(Debug, Default)]
struct FieldTally {
    plausible: usize,
    /// `(character key, raw value)` for each value that failed its check.
    implausible: Vec<(String, u32)>,
}

impl FieldTally {
    /// Count one character's value; it is kept only when `plausible`.
    fn check(&mut self, key: &str, raw: u32, plausible: bool) -> Option<u32> {
        if plausible {
            self.plausible += 1;
            Some(raw)
        } else {
            self.implausible.push((key.to_string(), raw));
            None
        }
    }

    fn total(&self) -> usize {
        self.plausible + self.implausible.len()
    }

    /// Whether the field reads right in this game version: unless most
    /// characters failed it.
    fn trusted(&self) -> bool {
        self.implausible.len() * 2 <= self.total()
    }

    /// e.g. `friendship 96/97 plausible (implausible: TravelerAnemo 0)`.
    fn describe(&self, name: &str) -> String {
        let mut text = format!("{name} {}/{} plausible", self.plausible, self.total());
        if !self.implausible.is_empty() {
            let samples: Vec<String> = self
                .implausible
                .iter()
                .take(3)
                .map(|(key, raw)| format!("{key} {raw}"))
                .collect();
            text.push_str(&format!(" (implausible: {}", samples.join(", ")));
            if self.implausible.len() > samples.len() {
                text.push_str(", ...");
            }
            text.push(')');
        }
        if !self.trusted() {
            text.push_str(", so omitted");
        }
        text
    }
}

/// e.g. `HuTao friendship 10 obtained 2022-03-01`, for the log.
fn describe_character_extras(key: &str, extra: &good::GiCharacter) -> String {
    let mut text = key.to_string();
    if let Some(level) = extra.friendship {
        text.push_str(&format!(" friendship {level}"));
    }
    if let Some(obtained) = extra
        .obtained_at
        .and_then(|secs| chrono::DateTime::from_timestamp(i64::from(secs), 0))
    {
        text.push_str(&format!(" obtained {}", obtained.format("%Y-%m-%d")));
    }
    text
}

/// A player property `gi_player` reports: its client `PROP_*` id, and the range
/// a real value falls in.
///
/// The ids are the game's own enum rather than anything in the Excel data, so
/// `teyvatme-game-data` cannot supply them. They have been stable since 1.0
/// (Grasscutter's `PlayerProperty.java` is the reference) and a 7.1 login
/// carries every one. A value outside its range is left out of `gi_player`
/// rather than sent: these numbers are only ever read as facts, and the
/// property matcher works by shape.
struct PlayerProp {
    id: u32,
    range: RangeInclusive<u64>,
}

/// `PROP_PLAYER_LEVEL`. 1..=60 is the tracker's own range for an account's
/// Adventure Rank, so nothing outside it could be stored anyway.
const PROP_ADVENTURE_RANK: PlayerProp = PlayerProp {
    id: 10013,
    range: 1..=60,
};
/// `PROP_PLAYER_EXP`, EXP toward the next rank. The bound only rules out a
/// misread (a timestamp, an id): a whole rank is far below it.
const PROP_ADVENTURE_EXP: PlayerProp = PlayerProp {
    id: 10014,
    range: 0..=10_000_000,
};
/// `PROP_PLAYER_WORLD_LEVEL`. 0..=9 is the tracker's range; World Level 9 is
/// real (a 7.1 account reports a limit of 9), Grasscutter's 0..=8 predates it.
const PROP_WORLD_LEVEL: PlayerProp = PlayerProp {
    id: 10019,
    range: 0..=9,
};
/// `PROP_PLAYER_WORLD_LEVEL_LIMIT`, the highest World Level the account may
/// choose.
const PROP_WORLD_LEVEL_LIMIT: PlayerProp = PlayerProp {
    id: 10039,
    range: 0..=9,
};
/// `PROP_PLAYER_RESIN`, Original Resin: refills can take it past the natural
/// cap, up to 2000.
/// The most profile cards kept per login: the account's own and those of
/// players whose profile was opened.
const MAX_PROFILES: usize = 8;

const PROP_RESIN: PlayerProp = PlayerProp {
    id: 10020,
    range: 0..=2_000,
};
/// `PROP_PLAYER_LEGENDARY_KEY`, Story Keys. Loose: only rules out a misread.
const PROP_STORY_KEYS: PlayerProp = PlayerProp {
    id: 10027,
    range: 0..=1_000,
};
/// `PROP_MAX_STAMINA`, in the game's units (24000 is the 240 it shows). Loose,
/// so a raised cap is not dropped; zero is not a stamina bar.
const PROP_MAX_STAMINA: PlayerProp = PlayerProp {
    id: 10010,
    range: 1..=100_000,
};

/// Why, and how often, an export fell short of the captured data.
///
/// The game data is baked into the binary at build time, so after a Genshin
/// version bump a lookup for a brand new character, set, weapon or material
/// simply fails and the entity disappears from the snapshot — on the dashboard
/// that is indistinguishable from never having owned it. Counting the misses
/// lets the caller say so.
///
/// Two buckets, because the two failures are not the same size and the UI
/// cannot tell them apart from a single count:
///
/// * `dropped` — the entity is not in the snapshot at all. This is what
///   [`is_empty`](Self::is_empty) and [`summary`](Self::summary) report, and
///   what the UI turns into an "Export incomplete" error toast.
/// * `degraded` — the entity *is* in the snapshot, but one of its fields fell
///   back to a default. Logged, never toasted: `unknown_skill` fires on every
///   single export for anyone who owns Kamisato Ayaka or Mona, because
///   `teyvatme-game-data` only ever indexes depot skill slots 0 and 1 plus the
///   energy skill, and their alternate-sprint skill (slot 2, e.g. 10013) is
///   absent from `skill_type_map` by construction rather than by version drift.
///   A permanent red toast for a condition that is always true would destroy
///   the signal value of the ones that mean something.
///
/// `saturated_currency` is deliberately left in the loud bucket: it is real,
/// rare data loss rather than a structural always-on miss.
///
/// It also carries what the export did hold, [`counts`](Self::counts).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportReport {
    dropped: BTreeMap<&'static str, usize>,
    degraded: BTreeMap<&'static str, usize>,
    counts: ExportCounts,
}

impl ExportReport {
    /// How many of each thing the export holds.
    pub fn counts(&self) -> ExportCounts {
        self.counts
    }

    /// An entity was left out of the export entirely.
    fn record_dropped(&mut self, reason: &'static str) {
        *self.dropped.entry(reason).or_default() += 1;
    }

    /// An entity was exported, but one of its fields kept a default value.
    fn record_degraded(&mut self, reason: &'static str) {
        *self.degraded.entry(reason).or_default() += 1;
    }

    /// Whether anything was dropped from the export.
    ///
    /// Degraded fields deliberately do not count: this is the predicate the UI
    /// uses to raise an error, and it must stay true only for gaps a user can
    /// act on.
    pub fn is_empty(&self) -> bool {
        self.dropped.is_empty()
    }

    /// One line, deterministically ordered summary of the dropped entities,
    /// e.g. `unknown_artifact: 3, unknown_material: 7`.
    pub fn summary(&self) -> String {
        summarize(&self.dropped)
    }

    /// Whether any exported entity had a field fall back to its default.
    pub fn has_degradations(&self) -> bool {
        !self.degraded.is_empty()
    }

    /// One line, deterministically ordered summary of the degraded fields.
    pub fn degraded_summary(&self) -> String {
        summarize(&self.degraded)
    }
}

fn summarize(counts: &BTreeMap<&'static str, usize>) -> String {
    counts
        .iter()
        .map(|(reason, count)| format!("{reason}: {count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Narrow a captured player property to the GOOD material count type.
///
/// The narrowing is this exporter's own choice, not an external constraint:
/// `Item.material.count` is a protobuf `uint32`, so every item-sourced count is
/// natively 32 bit and the map is typed to match, while player properties are
/// u64 (Mora alone caps at 9,999,999,999 in game). Nothing downstream requires
/// it — the tracker stores `Good.materials` as a Postgres `jsonb` column
/// (`prisma/schema.prisma`, `materials Json @default("{}")`) and writes the
/// value through verbatim, so a wider number would round-trip fine. Saturate
/// rather than wrap, so an implausible number stays implausibly large instead
/// of silently becoming a plausible small one, and report the saturation.
fn clamp_material_count(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// The GOOD (0 based) artifact level for a wire (1 based) level.
///
/// A real artifact is always level >= 1. A `Reliquary` that omits field 1
/// decodes as the proto3 default 0, and `0 - 1` underflows: a panic in debug,
/// `u32::MAX` in release. The release value then sails past `min_artifact_level`
/// — nothing is ever less than the minimum — and gets content hashed into
/// permanent tracker history, so drop the artifact instead.
fn artifact_export_level(wire_level: u32) -> Option<u32> {
    wire_level.checked_sub(1)
}

/// Read an avatar property and check it against the range the game can actually
/// report.
///
/// Reads the whole `PropValue`, not just field 4. The same number arrives in
/// `val` (field 4) or in the `value` oneof (`ival` field 2, `fval` field 3)
/// depending on the property and the game version, and reading only `val` made
/// every character whose level came through the oneof decode as 0 — out of
/// range, and so dropped from the export with the rest of its data. The decoder
/// lives in `teyvatme_protocol` beside the one for player properties, which hit
/// exactly this on the same message type; duplicating it here is what let the
/// two drift apart in the first place.
fn validated_avatar_prop(prop: &PropValue, range: RangeInclusive<u32>) -> Option<u32> {
    let raw = teyvatme_protocol::prop_value_any(prop)?;
    u32::try_from(raw).ok().filter(|v| range.contains(v))
}

/// A running GOOD material total, plus the first item id that contributed to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MaterialTotal {
    count: u32,
    first_item_id: u32,
}

/// What folding one item into the material map did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MaterialMerge {
    /// Counted. Either the key was free, or the same item id is contributing a
    /// second stack (the same material under two guids), which is a real total.
    Merged,
    /// Counted, but a *differently* id'd item already owned this GOOD key, so
    /// the exported number is the sum of two distinct items.
    MergedColliding { first_item_id: u32 },
    /// The item's name has no GOOD key, so nothing was counted.
    NoKey,
}

/// Add `count` to the running total for `key`.
///
/// Distinct item ids can share a display name, so collecting `(key, count)`
/// pairs into a map let one silently overwrite the other, with the winner
/// depending on hash order. Summing instead is deterministic, but it is only
/// *right* for genuinely identical items: 1031 GOOD keys in the baked game data
/// are claimed by more than one item id, and dozens of those pair a commonly
/// held item with an identically named quest prop (`CrystalChunk` = 101003 and
/// 339011, `ChilledMeat` = 100094 and 100705, `DeliciousGoldenCrab` = 108103
/// and 100244, ...). Holding both then over-counts the real stack.
///
/// Nothing in `material_map` distinguishes a prop from an item — it is a bare
/// `id -> display name` table — so the collision cannot be resolved here
/// without a curated `item_id -> GOOD key` table. Report it instead, so the
/// inflation is visible rather than silent.
///
/// Items whose name has no GOOD key at all (16 items are literally named
/// "？？？") are dropped rather than exported under `""`.
fn merge_material(
    totals: &mut HashMap<String, MaterialTotal>,
    key: String,
    item_id: u32,
    count: u32,
) -> MaterialMerge {
    if key.is_empty() {
        return MaterialMerge::NoKey;
    }
    match totals.entry(key) {
        Entry::Vacant(slot) => {
            slot.insert(MaterialTotal {
                count,
                first_item_id: item_id,
            });
            MaterialMerge::Merged
        }
        Entry::Occupied(mut slot) => {
            let total = slot.get_mut();
            total.count = total.count.saturating_add(count);
            if total.first_item_id == item_id {
                MaterialMerge::Merged
            } else {
                MaterialMerge::MergedColliding {
                    first_item_id: total.first_item_id,
                }
            }
        }
    }
}

/// What an export includes: the Genshin Optimizer settings the user edits, or
/// [`ExportSettings::for_tracker`] for a tracker upload.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExportSettings {
    pub include_characters: bool,
    pub include_artifacts: bool,
    pub include_weapons: bool,
    pub include_materials: bool,
    pub fake_initialize_4th_line: bool,

    pub min_character_level: u32,
    pub min_character_ascension: u32,
    pub min_character_constellation: u32,

    pub min_artifact_level: u32,
    pub min_artifact_rarity: u32,

    pub min_weapon_level: u32,
    pub min_weapon_refinement: u32,
    pub min_weapon_ascension: u32,
    pub min_weapon_rarity: u32,

    /// Give every artifact and weapon its game guid (`gi_guid`): live sync
    /// names items by it. Tracker uploads only; a Genshin Optimizer file has
    /// no use for it.
    #[serde(default)]
    pub item_guids: bool,

    /// Put `gi_chests` in. Tracker uploads only (the contract: never a file
    /// saved to a folder, never the clipboard): set by [`Self::for_tracker`]
    /// alone, and never saved with the user's settings, so settings read
    /// back from a file always leave it out.
    #[serde(skip)]
    pub chests: bool,
}

/// What a fresh install exports: every category, with the default minimums.
impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            include_characters: true,
            include_artifacts: true,
            include_weapons: true,
            include_materials: true,
            fake_initialize_4th_line: false,
            min_character_level: 1,
            min_character_ascension: 0,
            min_character_constellation: 0,
            min_artifact_level: 0,
            min_artifact_rarity: 3,
            min_weapon_level: 1,
            min_weapon_refinement: 0,
            min_weapon_ascension: 0,
            min_weapon_rarity: 3,
            item_guids: false,
            chests: false,
        }
    }
}

impl ExportSettings {
    /// What a tracker upload exports: the whole account, as captured.
    ///
    /// The tracker keeps the account's history; it is not an optimizer's
    /// input, so none of the Genshin Optimizer settings apply to it. Uploading
    /// with them kept every 1★ and 2★ artifact and weapon out of the tracker
    /// (the defaults alone set `min_*_rarity` to 3), and whatever else a user
    /// filtered out for Genshin Optimizer. Field by field:
    ///
    /// * `include_*`: all on. A section left out reads, on the tracker, as an
    ///   account that owns none of it.
    /// * `fake_initialize_4th_line`: off. It is a Genshin Optimizer workaround
    ///   that moves a 5★ three-liner's unactivated substat into `substats` and
    ///   rewrites the piece to level 4 with 4 rolls. Uploaded, it would store a
    ///   piece that does not exist, under a content hash the real piece never
    ///   has.
    /// * every `min_*`: 0, no minimum. That is below every real value, whether
    ///   the field counts from 0 (artifact level, ascensions, constellations)
    ///   or from 1 (character and weapon level, refinement, rarity). Values that
    ///   cannot be real are still left out, but by the export's own checks
    ///   (`CHARACTER_LEVEL_RANGE`, an artifact or weapon at level 0, ...), which
    ///   count them in the [`ExportReport`] instead of dropping them silently.
    ///
    /// Written out in full, without `..`, so a new setting does not compile
    /// until its tracker value has been chosen here.
    pub fn for_tracker() -> Self {
        Self {
            include_characters: true,
            include_artifacts: true,
            include_weapons: true,
            include_materials: true,
            fake_initialize_4th_line: false,
            min_character_level: 0,
            min_character_ascension: 0,
            min_character_constellation: 0,
            min_artifact_level: 0,
            min_artifact_rarity: 0,
            min_weapon_level: 0,
            min_weapon_refinement: 0,
            min_weapon_ascension: 0,
            min_weapon_rarity: 0,
            item_guids: true,
            chests: true,
        }
    }
}

/// How many of each thing an export holds.
///
/// For the log and the upload toast, so a user can hold the numbers against
/// the game's own (the bag says 1,122 weapons; did 1,122 go up?).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportCounts {
    pub characters: usize,
    pub artifacts: usize,
    pub weapons: usize,
    pub materials: usize,
    pub achievements: usize,
}

impl ExportCounts {
    fn of(good: &good::Good) -> Self {
        Self {
            characters: good.characters.len(),
            artifacts: good.artifacts.len(),
            weapons: good.weapons.len(),
            materials: good.materials.len(),
            achievements: good.gi_achievements.as_ref().map_or(0, Vec::len),
        }
    }
}

/// e.g. `103 characters, 1,780 artifacts, 1,122 weapons, 1,547 materials,
/// 1,840 achievements`.
impl std::fmt::Display for ExportCounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} characters, {} artifacts, {} weapons, {} materials, {} achievements",
            group_thousands(self.characters),
            group_thousands(self.artifacts),
            group_thousands(self.weapons),
            group_thousands(self.materials),
            group_thousands(self.achievements),
        )
    }
}

/// `1122` as `1,122`.
fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// The most expeditions `gi_tasks` lists (the contract's cap; the game has
/// five slots).
const MAX_EXPORTED_EXPEDITIONS: usize = 20;

/// One part of the planner's routine, as one message carried it.
#[derive(Clone, Debug, PartialEq)]
pub enum RoutinePart {
    Commissions(DailyCommissions),
    Abyss(AbyssPeriod),
    Expeditions(Vec<Expedition>),
    /// Everyone out on an expedition now (the expedition screen's reply):
    /// merged into the held list, whose others are not out.
    ExpeditionsOut(Vec<Expedition>),
    /// The characters just sent: added to the held list, the others kept.
    ExpeditionsSent(Vec<Expedition>),
    Home(HomeResources),
    Welkin(u32),
    /// The banner list's Epitomized Path (`GetGachaInfoRsp`).
    WishPath(EpitomizedPath),
    /// A resin clock candidate; kept only beside the resin held.
    Resin(ResinClock),
    /// The bosses' respawns and the weekly discounts.
    Bosses(BossList),
    /// The Original Resin spent today.
    ResinSpent(WeekResin),
    /// Paimon's Bargains, as opening it showed it.
    Bargains(Bargains),
    /// The Parametric Transformer's last use and recharge, from the login.
    Transformer(TransformerState),
    /// The Parametric Transformer was just used, at this unix time.
    TransformerUsed(u32),
}

/// Put each of `found` in `held` by its character, in place of what that
/// character held.
fn upsert_expeditions(held: &mut Vec<Expedition>, found: Vec<Expedition>) {
    for e in found {
        match held.iter_mut().find(|h| h.avatar_guid == e.avatar_guid) {
            Some(h) => *h = e,
            None => held.push(e),
        }
    }
}

/// The planner's routine as captured: each part `None` until its message
/// arrives.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Routine {
    commissions: Option<DailyCommissions>,
    abyss: Option<AbyssPeriod>,
    expeditions: Option<Vec<Expedition>>,
    home: Option<HomeResources>,
    welkin: Option<u32>,
    wish_path: Option<EpitomizedPath>,
    /// (resin, unix time of the next one).
    resin: Option<(u32, u32)>,
    bosses: Option<BossList>,
    /// Whether Katheryne's reward was taken today, from a believed
    /// commission progress notify.
    commission_claimed: Option<bool>,
    /// (spent, day of the week, when first said): see [`good::GiResinSpent`].
    resin_spent: Option<(u32, u32, u32)>,
    /// Paimon's Bargains and when the game last said it (unix seconds).
    bargains: Option<(Bargains, u32)>,
    /// The Parametric Transformer's last use and recharge.
    #[serde(default)]
    transformer: Option<TransformerState>,
}

/// Commission progress candidates (command id, reward id) followed while
/// none is learned; past this, the ones that never agreed are forgotten.
const MAX_COMMISSION_GUESSES: usize = 256;

/// How often a candidate must agree with the held list to be learned.
const COMMISSION_AGREEMENTS: u32 = 3;

/// The commission progress notify, learned from the notify itself: its
/// shape is a dozen messages' shape (see [`CommissionProgress`]), so only
/// candidates of the learned command and reward id are believed. Kept across
/// logins: the id is the same day after day.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct CommissionReward {
    learned: Option<(u16, u32)>,
    #[serde(with = "crate::handover::pairs")]
    guesses: BTreeMap<(u16, u32), CommissionGuess>,
}

/// What one candidate (command id, reward id) said so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct CommissionGuess {
    /// Times its count was the held list's.
    agreed: u32,
    /// Its last count.
    last: Option<u32>,
    /// Its count fell, but not to a new day's 0: it is some other message.
    ruled_out: bool,
}

/// The held account, as the session hand-over carries it between two runs of
/// the app ([`PlayerData::handover`] / [`PlayerData::resume`]). Items and
/// characters are their protobuf bytes (base64, so the file is JSON); the
/// rest is the state as held. Fields are private: the layout is the app's
/// own, versioned by `crate::handover::SessionHandover::v`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayerHandover {
    achievements: HashMap<u32, Achievement>,
    /// (avatar id, `AvatarInfo` bytes).
    characters: Vec<(u32, String)>,
    /// (item id, guid, `Item` bytes).
    items: Vec<(u32, u64, String)>,
    properties: HashMap<u32, u64>,
    anecdotes: Option<AnecdoteData>,
    routine: Routine,
    character_equip_guid_map: HashMap<u64, u32>,
    clock_secs: Option<u64>,
    pending_resin: Option<ResinClock>,
    nickname: Option<String>,
    profiles: Vec<teyvatme_protocol::SocialProfile>,
    spincrystals: Option<Vec<u32>>,
    collections: collections::CollectionsState,
    exploration: exploration::ExplorationState,
    endgame: endgame::EndgameState,
    commission_reward: CommissionReward,
    /// The login's UID ([`PlayerData::login_uid`]). Absent in a hand-over
    /// from 1.18.4 and earlier: the item guids' vote answers then.
    #[serde(default)]
    login_uid: Option<u32>,
    /// `gi_chests`' seen and opened chests this login (absent before the
    /// chests: none).
    #[serde(default)]
    chests: chests::ChestState,
    /// `gi_objects`' world objects this login (absent before them: none).
    #[serde(default)]
    objects: objects::ObjectState,
    /// The running client's version ([`PlayerData::note_client_version`]).
    /// Absent in a hand-over from builds before it: the chests' direct
    /// credits then wait for the next login's token request.
    #[serde(default)]
    client_version: Option<String>,
}

impl PlayerHandover {
    /// The login UID the account data carries ([`PlayerData::login_uid`]
    /// when written): the reader compares it with the sniffer's copy.
    pub fn login_uid(&self) -> Option<u32> {
        self.login_uid
    }

    /// Items and characters carried (diagnostics).
    pub fn counts(&self) -> (usize, usize) {
        (self.items.len(), self.characters.len())
    }
}

fn proto_b64(message: &impl protobuf::Message) -> Option<String> {
    use base64::Engine;
    message
        .write_to_bytes()
        .ok()
        .map(|bytes| base64::prelude::BASE64_STANDARD.encode(bytes))
}

fn proto_from_b64<M: protobuf::Message>(text: &str) -> Option<M> {
    use base64::Engine;
    let bytes = base64::prelude::BASE64_STANDARD.decode(text).ok()?;
    M::parse_from_bytes(&bytes).ok()
}

/// The parts a login sends, in the order they come (7.1-7.2: the bag,
/// characters and achievements within a second, the world enter and the
/// commissions 4 s later, the Travel Accounts book at 6 s, the exploration
/// points with the enemies defeated at 7 s; a second scene's at 10 s).
/// Once every one is held the login's data is complete and a snapshot
/// need only wait [`LOGIN_COMPLETE_QUIET_MS`] of quiet for the tail; a
/// part missing (a new account without the book, a part the matchers did
/// not recognise) keeps the apps' longer waits, which is what every login
/// got before 1.17.22.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoginParts {
    pub items: bool,
    pub characters: bool,
    pub achievements: bool,
    /// Whose world the player is in (the scene requests at the world enter).
    pub world: bool,
    pub commissions: bool,
    pub anecdotes: bool,
    /// The exploration points (`has_exploration_points`).
    pub exploration: bool,
}

/// How long a snapshot waits after the last new data once the login's
/// parts are all held: the burst is over, only its tail (a second scene's
/// exploration, 3.4 s after the first in the logs) may still come.
pub const LOGIN_COMPLETE_QUIET_MS: u64 = 3_000;

impl LoginParts {
    pub fn complete(self) -> bool {
        self.missing().is_empty()
    }

    /// The parts not held yet, named for the log.
    pub fn missing(self) -> Vec<&'static str> {
        [
            (self.items, "items"),
            (self.characters, "characters"),
            (self.achievements, "achievements"),
            (self.world, "world"),
            (self.commissions, "commissions"),
            (self.anecdotes, "anecdotes"),
            (self.exploration, "exploration"),
        ]
        .into_iter()
        .filter_map(|(held, name)| (!held).then_some(name))
        .collect()
    }
}

pub struct PlayerData {
    /// What tracker uploads leave out ([`Self::set_sharing`]).
    sharing: crate::sharing::Sharing,
    game_data: AnimeGameData,
    achievements: HashMap<u32, Achievement>,
    characters: HashMap<u32, AvatarInfo>,
    /// Captured inventory, keyed by `(item_id, guid)`.
    ///
    /// Virtual items (Primogem, Original Resin, Genesis Crystal, ...) all carry
    /// guid 0, so keying by guid alone made them overwrite one another and at
    /// most one of them ever reached the export.
    ///
    /// They now all survive, which is a visible output change: besides the four
    /// currencies the property pass overwrites anyway, the guid-0 ids include
    /// Character EXP (101), Adventure EXP (102), Companionship EXP (105) and
    /// Story Key (107), all four of which the tracker's material catalog
    /// accepts and would render as new rows. `export_genshin_optimizer_materials`
    /// drops zero counts so the empty ones do not appear; a real Story Key
    /// count does.
    items: HashMap<(u32, u64), Item>,
    /// [`account_uid`](Self::account_uid) as last read off `items`, until
    /// they change: every unclaimed message asks for it (the character
    /// updates are told apart by the account's guids), and reading it walks
    /// the whole inventory. Cleared wherever `items` is written.
    uid_cache: Cell<Option<Option<u32>>>,
    /// The UID the held login's token response stated
    /// ([`set_login_uid`](Self::set_login_uid)): what
    /// [`account_uid`](Self::account_uid) answers first. Per login: cleared
    /// by [`reset`](Self::reset).
    login_uid: Option<u32>,
    /// The disagreement last warned about: the login's UID, the guids'
    /// vote and which answer it gave (`login`, `items` or `withheld`), so a
    /// disagreement is said once, not on every read, and a change of answer
    /// within one login is said again.
    uid_disagreement: Cell<Option<(u32, Option<u32>, &'static str)>>,
    /// The disagreement warnings logged (tests count them).
    #[cfg(test)]
    uid_warnings: Cell<usize>,
    properties: HashMap<u32, u64>,
    /// The Travel Accounts book as the game last sent it in full. The game
    /// re-sends the whole book each time it is asked for it, so the newest
    /// copy replaces the old one rather than merging into it.
    anecdotes: Option<AnecdoteData>,
    /// What the planner's tasks are ticked from, each part as the game last
    /// sent it (each message is the whole state of its part).
    routine: Routine,

    character_equip_guid_map: HashMap<u64, u32>,

    /// The dump commit `game_data` was built from, for `gi_player.gameData`.
    game_data_sha: Option<String>,

    /// When the commands being applied arrived, in unix seconds: the
    /// packet's capture time (`set_clock`). What a message's own times are
    /// checked against; `None` until set.
    clock_secs: Option<u64>,
    /// A resin clock that came before any resin was held, waiting for it.
    pending_resin: Option<ResinClock>,
    /// The in-game name, from the login's player data.
    nickname: Option<String>,
    /// Profile cards seen this login, the account's own among them (the
    /// game also sends those of players whose profile is opened).
    profiles: Vec<teyvatme_protocol::SocialProfile>,
    /// The Radiant Spincrystals in the Serenitea Pot's music list (item ids),
    /// as the game last sent the list.
    spincrystals: Option<Vec<u32>>,
    /// The rest of `gi_collections`, and `gi_wardrobe`.
    collections: collections::CollectionsState,
    /// `gi_exploration`, as the exploration messages last said.
    exploration: exploration::ExplorationState,
    /// `gi_endgame`: the Theater's season state and the Stygian records.
    endgame: endgame::EndgameState,
    /// Not account data: kept by [`reset`](Self::reset).
    commission_reward: CommissionReward,
    /// `gi_chests`: the chests seen and opened this login.
    chests: chests::ChestState,
    /// `gi_objects`: the world objects seen this login, with their state.
    objects: objects::ObjectState,
    /// The running game client's version ("OSRELWin7.2.0_R…"), from its
    /// token request at login; `None` until one came. Not account data:
    /// kept by [`reset`](Self::reset) (the token request comes before the
    /// login's data that replaces the held account).
    client_version: Option<String>,
}

/// The Serenitea Pot's music ids lie in this range (7.1: Radiant Spincrystals
/// 101-9910, the tracks every Pot has up to 10002). A lone list of other
/// numbers is some other message.
const MUSIC_IDS: RangeInclusive<u64> = 100..=20_000;

/// The most tracks of the music list believed not to be Radiant Spincrystals
/// (7.1: 8, the ones every Pot starts with).
const MAX_OTHER_MUSIC: usize = 24;

/// The shortest music list believed (7.1 sent lone lists of one or two such
/// ids in other messages; every Pot has 8 tracks at the start).
const MIN_MUSIC: usize = 3;

impl PlayerData {
    pub fn new(game_data: AnimeGameData) -> Self {
        Self {
            game_data,
            achievements: HashMap::new(),
            characters: HashMap::new(),
            items: HashMap::new(),
            uid_cache: Cell::new(None),
            login_uid: None,
            uid_disagreement: Cell::new(None),
            #[cfg(test)]
            uid_warnings: Cell::new(0),
            properties: HashMap::new(),
            anecdotes: None,
            routine: Routine::default(),
            character_equip_guid_map: HashMap::new(),
            game_data_sha: None,
            clock_secs: None,
            pending_resin: None,
            nickname: None,
            profiles: Vec::new(),
            spincrystals: None,
            collections: collections::CollectionsState::default(),
            exploration: exploration::ExplorationState::default(),
            endgame: endgame::EndgameState::default(),
            commission_reward: CommissionReward::default(),
            chests: chests::ChestState::default(),
            objects: objects::ObjectState::default(),
            client_version: None,
            sharing: crate::sharing::Sharing::default(),
        }
    }

    /// Which parts tracker uploads leave out ([`Self::live_export`]). A
    /// setting, not captured data: clearing the data keeps it.
    pub fn set_sharing(&mut self, sharing: crate::sharing::Sharing) {
        // The chests are recorded only while shared: switched off, what was
        // held goes (switched on again, recording starts from then).
        if sharing.off.is_off(crate::sharing::Part::Chests) {
            self.chests.forget_chests();
        }
        if sharing.off.is_off(crate::sharing::Part::Objects) {
            self.objects.forget();
        }
        self.sharing = sharing;
    }

    pub fn sharing(&self) -> &crate::sharing::Sharing {
        &self.sharing
    }

    /// Name the dump commit `game_data` was built from, which exports then
    /// report as `gi_player.gameData`.
    pub fn with_game_data_sha(mut self, sha: Option<&str>) -> Self {
        self.game_data_sha = sha.map(str::to_owned);
        self
    }

    /// Forget everything captured about the account, keeping the game data.
    ///
    /// Reached from the UI's "Clear data" control via `Message::ClearData`, and
    /// when a new game connection delivers its first data, which stops a second
    /// account's inventory being merged into the first one's. Still the only way to drop captured
    /// state the game never announces a change for: destroyed items are tracked
    /// by [`remove_items`](Self::remove_items), but a stack whose count merely
    /// falls is only corrected by the next full inventory notify, which the
    /// game sends at login.
    /// When the commands about to be applied arrived (unix seconds).
    pub fn set_clock(&mut self, now_secs: u64) {
        self.clock_secs = Some(now_secs);
    }

    pub fn reset(&mut self) {
        self.achievements.clear();
        self.characters.clear();
        self.items.clear();
        self.uid_cache.set(None);
        self.login_uid = None;
        self.uid_disagreement.set(None);
        self.properties.clear();
        self.anecdotes = None;
        self.routine = Routine::default();
        self.pending_resin = None;
        self.nickname = None;
        self.profiles.clear();
        self.spincrystals = None;
        self.collections = collections::CollectionsState::default();
        self.chests = chests::ChestState::default();
        self.objects = objects::ObjectState::default();
        self.exploration = exploration::ExplorationState::default();
        self.endgame = endgame::EndgameState::default();
        self.character_equip_guid_map.clear();
    }

    /// Whether the held data is a whole account: an owned character and the
    /// bag. Every account has both (the Traveler, and gear), so an empty
    /// roster or bag is never the account's real state. It is what is held
    /// between a new login's bag and its character list (two messages of one
    /// burst), or for good when that login's connection drops in between: a
    /// snapshot taken then would tell the tracker the account owns no
    /// characters. Every upload and export path asks this first.
    pub fn holds_account(&self) -> bool {
        self.missing_for(&ExportSettings::for_tracker()).is_none()
    }

    /// What an export with `settings` needs that is not held yet
    /// ([`Self::holds_account`]): `"characters"` when it exports characters
    /// and no owned one is held, `"inventory"` when it exports gear or
    /// materials and the bag is empty. `None`: nothing is missing.
    pub fn missing_for(&self, settings: &ExportSettings) -> Option<&'static str> {
        let roster = self
            .characters
            .values()
            .any(|avatar| avatar.avatar_type == AVATAR_TYPE_FORMAL);
        if settings.include_characters && !roster {
            return Some("characters");
        }
        let bag =
            settings.include_artifacts || settings.include_weapons || settings.include_materials;
        if bag && self.items.is_empty() {
            return Some("inventory");
        }
        None
    }

    /// Whether nothing at all has been captured.
    #[cfg(any(test, feature = "test-support"))]
    pub fn is_empty(&self) -> bool {
        self.achievements.is_empty()
            && self.characters.is_empty()
            && self.items.is_empty()
            && self.properties.is_empty()
            && self.anecdotes.is_none()
            && self.routine == Routine::default()
            && self.spincrystals.is_none()
            && self.collections == collections::CollectionsState::default()
            && self.exploration == exploration::ExplorationState::default()
    }

    pub fn process_achievements(&mut self, achievements: &[Achievement]) {
        for achievement in achievements {
            self.achievements
                .insert(achievement.id, achievement.clone());
        }
    }

    /// Achievements as the game just sent them (`AchievementUpdateNotify`),
    /// returning how many changed. Kept only when every id is one the full
    /// list held and none goes back (a lower status, or a finish time lost):
    /// a list of other small records reads this way too. The game re-sends
    /// unchanged ones, so most change nothing.
    ///
    /// Changed means the status, the finish time or a known progress moved.
    /// The count of one that was finished and stays so keeps running
    /// (`gi_achievement_counts`): it is kept, and is not a change either, so
    /// it rides on the snapshots that happen anyway and never causes one.
    /// An update can carry a progress pair the full list did not (7.2 sends
    /// `1/1` on finished ones): that is kept, but on its own it is not a
    /// change, so a re-send differing only in it counts as no new data.
    pub fn apply_achievement_updates(&mut self, updates: &[Achievement]) -> usize {
        let forward = updates.iter().all(|update| {
            self.achievements.get(&update.id).is_some_and(|held| {
                update.status >= held.status
                    && (held.finish_timestamp.is_none() || update.finish_timestamp.is_some())
            })
        });
        if updates.is_empty() || !forward {
            return 0;
        }
        let mut changed = 0;
        for update in updates {
            let Some(held) = self.achievements.get_mut(&update.id) else {
                continue;
            };
            let still_finished = achievement_completed(held) && achievement_completed(update);
            let moved = update.status != held.status
                || update.finish_timestamp != held.finish_timestamp
                || (!still_finished
                    && matches!(
                        (held.progress, update.progress),
                        (Some(was), Some(now)) if was != now
                    ));
            let next = Achievement {
                progress: update.progress.or(held.progress),
                ..update.clone()
            };
            if *held != next {
                *held = next;
            }
            if moved {
                changed += 1;
            }
        }
        changed
    }

    /// Keep the Travel Accounts book from an `AnecdoteGetDataRsp`, replacing
    /// any earlier copy: each one is the whole book.
    pub fn process_anecdotes(&mut self, data: &AnecdoteData) {
        self.anecdotes = Some(data.clone());
    }

    /// Keep the Radiant Spincrystals if `records` is the Serenitea Pot's music
    /// list (7.1: `HomeAllUnlockedBgmIdListNotify`, at every login), replacing
    /// the earlier list; returns how many it holds, or `None` when this is
    /// another message.
    ///
    /// The list is one packed list of music ids alone, a shape some thirty
    /// other messages share, so it is told apart by its values: every one a
    /// music id, once, at least one of them a Radiant Spincrystal's (the game
    /// data's) and only a few others (the tracks every Pot starts with). On
    /// four recorded sessions only that message passed. A Pot with no Radiant
    /// Spincrystal yet is not told apart, so then nothing is exported.
    pub fn apply_collections(&mut self, records: &RecordsMessage) -> Option<usize> {
        if !records.records.is_empty() || !records.varints.is_empty() || records.lists.len() != 1 {
            return None;
        }
        let music = records.lists.values().next()?;
        if music.len() < MIN_MUSIC || !music.iter().all(|id| MUSIC_IDS.contains(id)) {
            return None;
        }
        let unique: HashSet<u64> = music.iter().copied().collect();
        if unique.len() != music.len() {
            return None;
        }
        let table = self.game_data.spincrystals().ok()?;
        let mut found: Vec<u32> = music
            .iter()
            .filter_map(|id| table.get(&u32::try_from(*id).ok()?).copied())
            .collect();
        if found.is_empty() || music.len() - found.len() > MAX_OTHER_MUSIC {
            return None;
        }
        found.sort_unstable();
        let count = found.len();
        self.spincrystals = Some(found);
        Some(count)
    }

    /// Whether Paimon's Bargains was read this session, which a purchase is
    /// read against.
    pub fn has_bargains(&self) -> bool {
        self.routine.bargains.is_some()
    }

    /// Take a shop purchase (`BuyGoodsRsp`'s goods): `true` when it was in
    /// the Paimon's Bargains held. A shop's goods list is no rarer than a
    /// shop, so only goods ids the Bargains sent are believed.
    pub fn apply_bargains_purchase(&mut self, goods: &[ShopEntry]) -> bool {
        let now = self.clock_secs.unwrap_or_default() as u32;
        let Some((bargains, at)) = self.routine.bargains.as_mut() else {
            return false;
        };
        if !bargains.apply_purchase(goods) {
            return false;
        }
        *at = now;
        true
    }

    /// Keep one part of the planner's routine, replacing what the game sent
    /// for it before.
    pub fn process_routine(&mut self, part: RoutinePart) {
        match part {
            RoutinePart::Commissions(found) => self.process_commission_list(found),
            RoutinePart::ResinSpent(found) => {
                let arrived = self.clock_secs.unwrap_or_default() as u32;
                let at = match self.routine.resin_spent {
                    Some((spent, day, at)) if (spent, day) == (found.spent, found.day) => at,
                    _ => arrived,
                };
                self.routine.resin_spent = Some((found.spent, found.day, at));
            }
            RoutinePart::Abyss(found) => self.routine.abyss = Some(found),
            RoutinePart::Expeditions(found) => self.routine.expeditions = Some(found),
            RoutinePart::ExpeditionsOut(out) => {
                let held = self.routine.expeditions.get_or_insert_with(Vec::new);
                // Not listed: collected, so no longer out (issue #67).
                for e in held.iter_mut() {
                    if e.is_out() && !out.iter().any(|o| o.avatar_guid == e.avatar_guid) {
                        e.state = 0;
                    }
                }
                upsert_expeditions(held, out);
            }
            RoutinePart::ExpeditionsSent(sent) => {
                upsert_expeditions(self.routine.expeditions.get_or_insert_with(Vec::new), sent);
            }
            RoutinePart::Home(found) => self.routine.home = Some(found),
            RoutinePart::Welkin(days) => self.routine.welkin = Some(days),
            RoutinePart::WishPath(found) => self.routine.wish_path = Some(found),
            // In co-op the reply lists the host's bosses: kept, it replaced
            // every time of the player's own with the host's.
            RoutinePart::Bosses(_) if self.in_another_world() => {
                tracing::debug!("bosses of another player's world: not kept");
            }
            RoutinePart::Bosses(found) => match &mut self.routine.bosses {
                // A reply in play lists only some of the bosses (on 7.2, the
                // ones with a single spot): it says nothing of the others,
                // so they keep their times. Replacing the list lost them
                // from every snapshot after such a reply.
                Some(held) => {
                    held.respawns.extend(found.respawns);
                    if found.weekly.is_some() {
                        held.weekly = found.weekly;
                    }
                }
                None => self.routine.bosses = Some(found),
            },
            RoutinePart::Bargains(found) => {
                let at = self.clock_secs.unwrap_or_default() as u32;
                self.routine.bargains = Some((found, at));
            }
            RoutinePart::Transformer(found) => self.routine.transformer = Some(found),
            RoutinePart::TransformerUsed(used_at) => {
                // The use itself carries no recharge: the one held, else the game's.
                let cooldown = self.routine.transformer.map_or(
                    teyvatme_protocol::TRANSFORMER_COOLDOWN_SECS as u32,
                    |held| held.cooldown,
                );
                self.routine.transformer = Some(TransformerState { used_at, cooldown });
            }
            RoutinePart::Resin(clock) => {
                // A three-number shape a dozen messages share: believed only
                // when its time is the next resin's, at most 8 minutes from
                // when it came, and one of its numbers is exactly the resin
                // held. Before the properties (the first copy comes before
                // the login data) it waits for them.
                let Some(arrived) = self.clock_secs else {
                    return;
                };
                let at = u64::from(clock.next_at);
                if at + RESIN_CLOCK_SLACK_SECS < arrived
                    || at > arrived + RESIN_REGEN_SECS + RESIN_CLOCK_SLACK_SECS
                {
                    tracing::debug!("a resin clock candidate whose time is not the next resin's");
                    return;
                }
                if self.properties.contains_key(&PROP_RESIN.id) {
                    self.check_resin_clock(&clock);
                } else {
                    self.pending_resin = Some(clock);
                }
            }
        }
    }

    /// Keep the login's commission list. A list whose count could not be
    /// told apart from its city keeps the count held while progress notifies
    /// are believed (they come with every scene, and correct it at once).
    fn process_commission_list(&mut self, mut found: DailyCommissions) {
        if let Some(held) = self.routine.commissions
            && found.finished.is_none()
            && held.total == found.total
            && self.commission_reward.learned.is_some()
        {
            found.finished = held.finished;
        }
        if found
            .finished
            .is_some_and(|finished| finished < found.total)
        {
            self.routine.commission_claimed = Some(false);
        }
        self.routine.commissions = Some(found);
    }

    /// Apply a commission progress candidate (`command_id`'s): the day's
    /// count and whether Katheryne's reward was taken. Believed only once
    /// learned: a candidate whose count was the held list's three times and
    /// never fell except to a new day's 0 (progress only ever adds; the
    /// other messages of this shape say other numbers). Returns whether
    /// anything changed.
    pub fn apply_commission_progress(
        &mut self,
        command_id: u16,
        found: &CommissionProgress,
    ) -> bool {
        let Some(held) = self.routine.commissions else {
            return false;
        };
        let total = held.total;
        // The count and the taken flag are both small and left off at 0: the
        // flag is only ever set with every commission done.
        let (finished, claimed) = match found.counts.as_slice() {
            [] => (0, false),
            [n] if *n <= total => (*n, false),
            [a, b] if (*a, *b) == (total, 1) || (*a, *b) == (1, total) => (total, true),
            _ => return false,
        };
        let key = (command_id, found.reward_id);
        let learning = &mut self.commission_reward;
        if learning.learned != Some(key) {
            if learning.guesses.len() >= MAX_COMMISSION_GUESSES {
                learning.guesses.retain(|_, guess| guess.agreed > 0);
            }
            if learning.guesses.len() >= MAX_COMMISSION_GUESSES {
                learning.guesses.clear();
            }
            let guess = learning.guesses.entry(key).or_default();
            if guess.last.is_some_and(|last| finished < last) && finished != 0 {
                guess.ruled_out = true;
            }
            guess.last = Some(finished);
            if held.finished == Some(finished) {
                guess.agreed += 1;
            }
            if guess.ruled_out || guess.agreed < COMMISSION_AGREEMENTS {
                return false;
            }
            tracing::info!(
                command_id,
                reward_id = found.reward_id,
                "learned the commission progress notify"
            );
            learning.learned = Some(key);
            learning.guesses.clear();
        }
        let before = (self.routine.commissions, self.routine.commission_claimed);
        self.routine.commissions = Some(DailyCommissions {
            total,
            finished: Some(finished),
        });
        self.routine.commission_claimed = Some(claimed);
        before != (self.routine.commissions, self.routine.commission_claimed)
    }

    pub fn set_nickname(&mut self, nickname: String) {
        self.nickname = Some(nickname);
    }

    /// Keep a profile card, replacing an earlier one of the same player; at
    /// most [`MAX_PROFILES`], the newest kept. The account's own card is
    /// never the one dropped: it comes once, at login, so eight other
    /// players' cards after it lost the name card, picture, birthday and
    /// signature until the next login.
    pub fn process_profile(&mut self, profile: teyvatme_protocol::SocialProfile) {
        self.profiles.retain(|held| held.uid != profile.uid);
        if self.profiles.len() >= MAX_PROFILES {
            let own = self.account_uid();
            let oldest = self
                .profiles
                .iter()
                .position(|held| Some(held.uid) != own)
                .unwrap_or(0);
            self.profiles.remove(oldest);
        }
        self.profiles.push(profile);
    }

    /// The account's own profile card, and which of its texts is the
    /// nickname: the one equal to the login's nickname, else the only text.
    fn own_profile(&self) -> Option<(&teyvatme_protocol::SocialProfile, Option<usize>)> {
        let uid = self.account_uid()?;
        let card = self.profiles.iter().find(|card| card.uid == uid)?;
        let nickname = match &self.nickname {
            Some(name) => card.texts.iter().position(|text| text == name),
            None if card.texts.len() == 1 => Some(0),
            None => None,
        };
        Some((card, nickname))
    }

    pub fn process_properties(&mut self, new_props: &HashMap<u32, u64>) {
        for (k, v) in new_props {
            self.properties.insert(*k, *v);
        }
        if let Some(clock) = self.pending_resin.take() {
            self.check_resin_clock(&clock);
        }
        self.resin_clock_follows_the_resin();
    }

    /// The clock's resin is the resin held. Spending (or a refill) changes
    /// the property without a clock the matcher can believe: at 0 the
    /// game's message leaves the number out. The next resin's time does not
    /// move with a spend, so it is kept while it is still ahead; a clock
    /// whose time has passed says nothing and goes, and `gi_player.resin`
    /// alone is exported until the game sends the next one.
    fn resin_clock_follows_the_resin(&mut self) {
        let Some(held) = self.properties.get(&PROP_RESIN.id).copied() else {
            return;
        };
        let Some((value, next_at)) = self.routine.resin else {
            return;
        };
        if u64::from(value) == held {
            return;
        }
        let ahead = self.clock_secs.is_some_and(|now| u64::from(next_at) > now);
        self.routine.resin = match u32::try_from(held) {
            Ok(held) if ahead => Some((held, next_at)),
            _ => None,
        };
    }

    /// Keep a resin clock whose time already checked out, when one of its
    /// numbers is exactly the resin held.
    fn check_resin_clock(&mut self, clock: &ResinClock) {
        let held = self.properties.get(&PROP_RESIN.id).copied();
        match held.and_then(|held| clock.values.iter().find(|v| u64::from(**v) == held)) {
            Some(value) => self.routine.resin = Some((*value, clock.next_at)),
            None => tracing::debug!("a resin clock candidate beside no held resin"),
        }
    }

    pub fn process_characters(&mut self, avatars: &[AvatarInfo]) {
        // Rebuild the equip map for exactly the avatars this packet describes,
        // so gear that was moved or unequipped stops being attributed to whoever
        // held it at login. Avatars the packet does not mention keep their
        // mapping: avatar packets have no minimum roster size, so a partial
        // notify must not wipe everyone else's equipment.
        //
        // The roster can list a character twice: the owned (formal, type 1)
        // avatar and a mirror copy (type 3) under the same avatar id. Seen on
        // 7.1 for Varka, Vesna and the Traveler (108 entries, 104 ids).
        // Characters are keyed by avatar id, so whichever came last won, and a
        // mirror replacing the owned avatar dropped the character from the
        // export. The owned one always wins. The Imaginarium Theater lends
        // type 3 copies of owned characters too, alone (7.1: a six-avatar
        // lineup on command 28207, then one `AvatarAddNotify` per pick), so
        // copies are skipped *before* the equip map is touched: clearing it
        // first stripped each picked character's weapon and artifacts from the
        // export until the next login.
        let owned: HashSet<u32> = self
            .characters
            .values()
            .chain(avatars)
            .filter(|avatar| avatar.avatar_type == AVATAR_TYPE_FORMAL)
            .map(|avatar| avatar.avatar_id)
            .collect();
        let taken: Vec<&AvatarInfo> = avatars
            .iter()
            .filter(|avatar| {
                let copy =
                    avatar.avatar_type != AVATAR_TYPE_FORMAL && owned.contains(&avatar.avatar_id);
                if copy {
                    tracing::debug!(
                        avatar_id = avatar.avatar_id,
                        avatar_type = avatar.avatar_type,
                        "keeping the owned avatar over a non-formal copy"
                    );
                }
                !copy
            })
            .collect();

        let updated: HashSet<u32> = taken.iter().map(|avatar| avatar.avatar_id).collect();
        self.character_equip_guid_map
            .retain(|_, avatar_id| !updated.contains(avatar_id));

        for avatar in taken {
            for guid in &avatar.equip_guid_list {
                self.character_equip_guid_map
                    .insert(*guid, avatar.avatar_id);
            }
            self.characters.insert(avatar.avatar_id, avatar.clone());
            // The characters' guids can back the items' vote.
            self.uid_cache.set(None);
        }
    }

    /// Fold an inventory notify into the captured item set.
    ///
    /// Additions arrive here; destructions arrive at
    /// [`remove_items`](Self::remove_items), so the captured inventory tracks
    /// the account for the whole session rather than only growing.
    pub fn process_items(&mut self, items: &[Item]) {
        for item in items {
            // Item 120292 is a quest prop named `"Adventurer's Experience"`,
            // which maps onto the same GOOD key as the real item 104002. Keeping
            // it would inflate the real stack now that counts are summed.
            if item.item_id == 120292 && item.has_material() {
                continue;
            }

            // Mora is exported from the player property map (see
            // `EXPORTED_CURRENCY_PROPERTIES`), which is authoritative for it;
            // keeping the item too would give the same key two sources.
            if item.item_id == 202 && item.has_material() {
                continue;
            }

            if (item.has_material() || item.has_equip() || item.has_furniture())
                && self
                    .items
                    .insert((item.item_id, item.guid), item.clone())
                    .is_none()
            {
                // A new guid can change the vote; a replaced item's can't.
                self.uid_cache.set(None);
            }
        }
    }

    /// Apply a few changed items (`StoreItemChangeNotify`), returning how
    /// many were the captured account's.
    ///
    /// The matcher reports *candidates* found by shape, so only items whose
    /// guid's top half is the account's UID (read off the held inventory, see
    /// `guid_uid`) are taken; with no inventory held there is no
    /// UID and nothing is taken (the login's full send comes first anyway). A
    /// material whose count is now 0 is dropped. Zero means "some other
    /// packet", as for [`Self::remove_items`].
    pub fn change_items(&mut self, items: &[Item]) -> usize {
        // The guids' own UID: what an item's guid is compared against.
        let Some(uid) = self.guid_uid() else {
            return 0;
        };
        let mine: Vec<Item> = items
            .iter()
            .filter(|item| item.guid >> 32 == u64::from(uid))
            .cloned()
            .collect();
        let mut gone = Vec::new();
        let mut kept = Vec::new();
        for item in mine.iter() {
            if item.has_material() && item.material().count == 0 {
                gone.push(item.guid);
            } else {
                kept.push(item.clone());
            }
        }
        self.process_items(&kept);
        self.remove_items(&gone);
        mine.len()
    }

    /// Drop items the game says are gone, returning how many were actually held.
    ///
    /// The guids come from `teyvatme_protocol`'s delete matcher, which reports
    /// *candidates*: the packet shape it keys on is shared with roughly two
    /// dozen other messages. This intersection is what makes acting on them
    /// safe, and it is why the return value matters — a caller should treat
    /// zero as "that was some other packet" rather than as a deletion of
    /// nothing, and must not stamp an inventory-changed timestamp for it.
    ///
    /// Guid 0 is never removed. Virtual items (Primogems, resin) all carry it,
    /// so they are keyed by item id alone; a delete list cannot legitimately
    /// contain it, and honouring one would wipe every currency at once.
    pub fn remove_items(&mut self, guids: &[u64]) -> usize {
        let doomed: HashSet<u64> = guids.iter().copied().filter(|guid| *guid != 0).collect();
        if doomed.is_empty() {
            return 0;
        }

        let before = self.items.len();
        self.items.retain(|(_, guid), _| !doomed.contains(guid));
        let removed = before - self.items.len();
        if removed > 0 {
            self.uid_cache.set(None);
        }

        // Gear is unequipped before it can be destroyed, so this is normally
        // already empty of these guids -- but a stale mapping would attribute a
        // destroyed artifact's slot to whoever last held it.
        self.character_equip_guid_map
            .retain(|guid, _| !doomed.contains(guid));

        removed
    }

    pub fn export_achievements(&self) -> Result<Vec<u32>> {
        let mut ids = Vec::new();
        for ach in self.achievements.values() {
            if achievement_completed(ach) {
                ids.push(ach.id);
            }
        }
        Ok(ids)
    }

    /// `gi_achievement_times`: when each completed achievement was finished,
    /// for those the game sent a plausible time for.
    ///
    /// The same achievements as [`export_achievements`](Self::export_achievements)
    /// and never more, so the two keys cannot disagree. A time outside
    /// [`plausible_time`]'s window is left out rather than sent; pre-1.0
    /// accounts are known to carry finished achievements with no time at all.
    fn export_achievement_times(&self, now_secs: u64) -> BTreeMap<u32, u32> {
        let mut times = BTreeMap::new();
        let mut implausible: Vec<(u32, u32)> = Vec::new();
        for ach in self.achievements.values() {
            if !achievement_completed(ach) {
                continue;
            }
            let Some(finished) = ach.finish_timestamp else {
                continue;
            };
            if plausible_time(u64::from(finished), now_secs) {
                times.insert(ach.id, finished);
            } else {
                implausible.push((ach.id, finished));
            }
        }
        if !implausible.is_empty() {
            implausible.sort_unstable();
            tracing::warn!(
                count = implausible.len(),
                sample = ?&implausible[..implausible.len().min(3)],
                "achievement finish times outside 2020-09-15..now were left out"
            );
        }
        times
    }

    /// `gi_achievement_progress`: how far each unfinished achievement is, for
    /// those with a total; `None` when no progress was captured.
    fn export_achievement_progress(&self) -> Option<BTreeMap<u32, good::GiAchievementProgress>> {
        let out: BTreeMap<u32, good::GiAchievementProgress> = self
            .achievements
            .values()
            .filter(|ach| !achievement_completed(ach))
            .filter_map(|ach| {
                let (progress, total) = ach.progress?;
                (total > 0).then_some((ach.id, good::GiAchievementProgress { progress, total }))
            })
            .collect();
        (!out.is_empty()).then_some(out)
    }

    /// `gi_achievement_counts` (contract v1, agreed with the tracker
    /// 2026-12-08): the count of each finished achievement the game sent one
    /// for, also one equal to its goal; `None` when there is none. The game
    /// leaves a count of 0 off the wire, so 0 is never written.
    fn export_achievement_counts(&self) -> Option<BTreeMap<u32, u32>> {
        let out: BTreeMap<u32, u32> = self
            .achievements
            .values()
            .filter(|ach| achievement_completed(ach) && ACHIEVEMENT_COUNT_IDS.contains(&ach.id))
            .filter_map(|ach| {
                let (count, _) = ach.progress?;
                (count > 0).then_some((ach.id, count))
            })
            .take(MAX_ACHIEVEMENT_COUNTS)
            .collect();
        (!out.is_empty()).then_some(out)
    }

    /// `gi_anecdotes`, per the tracker contract (`GI_ANECDOTES.md`), or `None`
    /// when the book was not captured.
    ///
    /// The matcher only accepts a book whose every value is within the
    /// contract's ranges; they are checked again here because the tracker
    /// drops anything outside them and this is the last place to notice. A
    /// wish time outside [`plausible_time`]'s window leaves out the wish.
    fn export_anecdotes(&self, now_secs: u64) -> Option<good::GiAnecdotes> {
        let book = self.anecdotes.as_ref()?;

        let anecdotes: BTreeMap<u32, good::GiAnecdote> = book
            .anecdotes
            .iter()
            .filter(|entry| {
                ANECDOTE_IDS.contains(&entry.id)
                    && entry.state <= MAX_ANECDOTE_STATE
                    && entry.finish_count <= MAX_ANECDOTE_FINISH_COUNT
            })
            .map(|entry| {
                (
                    entry.id,
                    good::GiAnecdote {
                        state: entry.state,
                        finish_count: entry.finish_count,
                    },
                )
            })
            .collect();
        if anecdotes.len() != book.anecdotes.len() || anecdotes.len() > MAX_ANECDOTES {
            tracing::warn!(
                captured = book.anecdotes.len(),
                kept = anecdotes.len(),
                "anecdote entries outside the contract's ranges; not exporting gi_anecdotes"
            );
            return None;
        }

        let mut unlocked_areas: Vec<u32> = book
            .unlocked_areas
            .iter()
            .copied()
            .filter(|area| ANECDOTE_AREA_IDS.contains(area))
            .collect();
        unlocked_areas.sort_unstable();
        unlocked_areas.dedup();

        let wish = book.wish.and_then(|wish| {
            if plausible_time(u64::from(wish.last_wish_time), now_secs) {
                Some(good::GiAnecdoteWish {
                    npc_id: wish.npc_id,
                    last_wish_time: wish.last_wish_time,
                })
            } else {
                tracing::warn!(
                    time = wish.last_wish_time,
                    "anecdote wish time outside 2020-09-15..now; leaving out the wish"
                );
                None
            }
        });

        Some(good::GiAnecdotes {
            anecdotes,
            unlocked_areas,
            reward: book.reward.map(|reward| good::GiAnecdoteReward {
                index: reward.index,
                progress: reward.progress,
                target: reward.target,
            }),
            wish,
        })
    }

    /// `gi_tasks`, per the tracker contract (`GI_TASKS.md`), or `None` when
    /// none of it was captured. A part whose values fall outside the
    /// contract's ranges is left out (the tracker would drop it).
    fn export_tasks(&self, now_secs: u64) -> Option<good::GiTasks> {
        let routine = &self.routine;
        let time_ok = |secs: u32| plausible_time(u64::from(secs), now_secs);
        let commissions = routine.commissions.and_then(|found| {
            let finished = found.finished?;
            (found.total >= 1 && finished <= found.total).then_some(good::GiCommissions {
                finished,
                total: found.total,
                claimed: routine.commission_claimed,
            })
        });
        let abyss = routine.abyss.and_then(|found| {
            let ok = time_ok(found.start)
                && found.end > found.start
                && found.stars <= found.max_stars
                && found.max_stars >= 1;
            if !ok {
                tracing::warn!(
                    ?found,
                    "abyss period outside the contract's ranges; left out"
                );
            }
            ok.then_some(good::GiAbyss {
                start: found.start,
                end: found.end,
                stars: found.stars,
                max_stars: found.max_stars,
            })
        });
        let expeditions = routine.expeditions.as_ref().and_then(|all| {
            let mut out: Vec<good::GiExpedition> = all
                .iter()
                .filter(|e| e.is_out() && time_ok(e.start_time))
                .map(|e| good::GiExpedition {
                    character: self.character_key_by_guid(e.avatar_guid),
                    id: e.expedition_id,
                    start: e.start_time,
                    hours: e.hours,
                    done_at: e.done_at(),
                })
                .collect();
            out.sort_by(|a, b| (a.done_at, &a.character).cmp(&(b.done_at, &b.character)));
            if out.len() > MAX_EXPORTED_EXPEDITIONS {
                tracing::warn!(
                    out = out.len(),
                    "more expeditions out than slots exist; left out"
                );
                return None;
            }
            Some(out)
        });
        let realm = routine.home.and_then(|found| {
            (found.realm_currency <= found.realm_currency_limit).then_some(good::GiRealm {
                value: found.realm_currency,
                limit: found.realm_currency_limit,
            })
        });
        let welkin = routine.welkin.map(|days| good::GiWelkin { days });
        let wish_path = routine.wish_path.and_then(|path| {
            // The id must be a weapon the game data knows: see EpitomizedPath.
            let Ok(weapon) = self.game_data.get_weapon(path.item_id) else {
                tracing::warn!(
                    item_id = path.item_id,
                    "the Epitomized Path names no known weapon; left out"
                );
                return None;
            };
            Some(good::GiWishPath {
                weapon: good::to_good_key(&weapon.name),
                points: path.points,
                max: path.max_points,
            })
        });
        let resin = routine
            .resin
            // It points up to 8 minutes past the capture.
            .filter(|(_, next_at)| {
                plausible_time(
                    u64::from(*next_at).saturating_sub(RESIN_REGEN_SECS),
                    now_secs,
                )
            })
            .map(|(value, next_at)| good::GiResin { value, next_at });
        let bosses = routine.bosses.as_ref();
        let tasks = good::GiTasks {
            commissions,
            abyss,
            expeditions,
            realm,
            welkin,
            wish_path,
            resin,
            weekly_bosses: bosses.and_then(|b| b.weekly).map(|w| good::GiWeeklyBosses {
                left: w.left(),
                used: Some(w.used),
                limit: w.limit,
                cost: w.cost,
                full_cost: w.full_cost,
            }),
            ar_rewards: self.collections.ar_rewards.clone(),
            sign_ins: self.export_sign_ins(),
            respawns: bosses.map(|b| b.respawns.clone()),
            resin_spent: routine
                .resin_spent
                .filter(|(_, _, at)| plausible_time(u64::from(*at), now_secs))
                .map(|(value, day, at)| good::GiResinSpent { value, day, at }),
            bargains: routine
                .bargains
                .as_ref()
                .filter(|(_, at)| plausible_time(u64::from(*at), now_secs))
                .and_then(|(found, at)| self.export_bargains(found, *at)),
            transformer: routine
                .transformer
                .filter(|state| plausible_time(u64::from(state.used_at), now_secs))
                .map(|state| good::GiTransformer {
                    used_at: state.used_at,
                    ready_at: state.used_at.saturating_add(state.cooldown),
                }),
        };
        (!tasks.is_empty()).then_some(tasks)
    }

    /// `gi_tasks.bargains`, or `None` when an item has no GOOD key.
    fn export_bargains(&self, found: &Bargains, at: u32) -> Option<good::GiBargains> {
        let key = |id: u32| match self.game_data.get_material(id) {
            Ok(name) => Some(good::to_good_key(name)),
            Err(_) => {
                tracing::warn!(item_id = id, "no game data for a Bargains item; left out");
                None
            }
        };
        let fates = found
            .fates
            .iter()
            .map(|fate| {
                Some(good::GiFateStock {
                    item: key(fate.item)?,
                    currency: key(fate.currency)?,
                    cost: fate.cost,
                    bought: fate.bought,
                    limit: fate.limit,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(good::GiBargains {
            at,
            bought: found.bought_any,
            fates,
        })
    }

    /// `gi_exploration`, or `None` when none of it was captured.
    fn export_exploration(&self) -> Option<good::GiExploration> {
        let state = &self.exploration;
        let out = good::GiExploration {
            statues: state.statues.as_ref().map(|all| {
                all.iter()
                    .map(|(city, (level, oculi))| {
                        (
                            *city,
                            good::GiStatue {
                                level: *level,
                                oculi: *oculi,
                            },
                        )
                    })
                    .collect()
            }),
            offerings: state.offerings.clone(),
            scenes: (!state.scenes.is_empty()).then(|| {
                state
                    .scenes
                    .iter()
                    .map(|(scene, (points, areas))| {
                        (
                            *scene,
                            good::GiScene {
                                points: points.iter().copied().collect(),
                                areas: areas.iter().copied().collect(),
                            },
                        )
                    })
                    .collect()
            }),
            explore: state.explore.clone(),
            reputation: state.reputation.clone(),
            domains_cleared: self.collections.domains_cleared.clone(),
            tribal_chapters: self.collections.tribal_chapters.as_ref().map(|chapters| {
                chapters
                    .iter()
                    .map(|(id, (state, started))| {
                        let state = match state {
                            1 => "notOpen",
                            2 => "locked",
                            3 => "open",
                            _ => "finished",
                        };
                        (
                            *id,
                            good::GiTribalChapter {
                                state: state.to_string(),
                                started_at: *started,
                            },
                        )
                    })
                    .collect()
            }),
        };
        (!out.is_empty()).then_some(out)
    }

    /// The GOOD key of the character with this avatar guid, if the roster was
    /// captured and the game data knows them.
    fn character_key_by_guid(&self, guid: u64) -> Option<String> {
        let avatar = self
            .characters
            .values()
            .find(|avatar| avatar.guid == guid && avatar.avatar_type == AVATAR_TYPE_FORMAL)?;
        let name = self.game_data.get_character(avatar.avatar_id).ok()?;
        Some(good::to_good_key(name)).filter(|key| !key.is_empty())
    }

    /// A captured player property, if it lies in the range a real one can.
    ///
    /// An out-of-range value is pushed onto `rejected` as `(id, value)`.
    fn plausible_property(&self, prop: &PlayerProp, rejected: &mut Vec<(u32, u64)>) -> Option<u32> {
        let value = *self.properties.get(&prop.id)?;
        match u32::try_from(value) {
            Ok(narrow) if prop.range.contains(&value) => Some(narrow),
            _ => {
                rejected.push((prop.id, value));
                None
            }
        }
    }

    /// The UID the held login's token response stated, if it was adopted
    /// (see `crate::decode::adopt_login_uid`).
    pub fn login_uid(&self) -> Option<u32> {
        self.login_uid
    }

    /// Take the held login's UID from its token response (`None`: it stated
    /// none). Only for the login whose data is held: only
    /// `crate::decode::adopt_login_uid` calls it, so no app can stamp a UID
    /// outside that rule.
    pub(crate) fn set_login_uid(&mut self, uid: Option<u32>) {
        self.login_uid = uid;
    }

    /// The account UID, where it comes from (`login`: the token response;
    /// `items`: the item guids' vote) or that it is withheld, without a word
    /// logged.
    ///
    /// The login's UID, unless the guids' vote names another one and the
    /// characters back that vote ([`Self::characters_back_uid`]): a
    /// character is always the account's own, so that is direct evidence of
    /// whose data is held, and a login UID contradicting it was misread,
    /// is stale or was forged. With no vote yet (before the bag), a vote the
    /// characters do not back (a bag heavy with other players' items) or
    /// agreement, the login's UID answers, as long as the characters by
    /// themselves do not name another UID ([`Self::characters_uid`]). When
    /// they do and no vote they back says so too, no UID is believed for now
    /// (`withheld`): an export without one is refused where one is needed,
    /// while a confident wrong one would be filed under that account.
    fn resolved_uid(&self) -> ResolvedUid {
        let guids = self.guid_uid();
        let Some(login) = self.login_uid else {
            return ResolvedUid {
                uid: guids,
                source: guids.map(|_| "items"),
            };
        };
        if let Some(guids) = guids
            && guids != login
            && self.characters_back_uid(u64::from(guids))
        {
            return ResolvedUid {
                uid: Some(guids),
                source: Some("items"),
            };
        }
        if self
            .characters_uid()
            .is_some_and(|characters| characters != login)
        {
            return ResolvedUid {
                uid: None,
                source: Some("withheld"),
            };
        }
        ResolvedUid {
            uid: Some(login),
            source: Some("login"),
        }
    }

    /// The account UID: see [`Self::resolved_uid`]. A disagreement between
    /// the login's UID and the guids' vote or the characters is warned of
    /// once per pair and answer.
    pub fn account_uid(&self) -> Option<u32> {
        let resolved = self.resolved_uid();
        let Some(login) = self.login_uid else {
            return resolved.uid;
        };
        let guids = self.guid_uid();
        let disagreement =
            guids.is_some_and(|guids| guids != login) || resolved.source == Some("withheld");
        let key = (login, guids, resolved.source.unwrap_or("none"));
        if disagreement && self.uid_disagreement.get() != Some(key) {
            self.uid_disagreement.set(Some(key));
            #[cfg(test)]
            self.uid_warnings.set(self.uid_warnings.get() + 1);
            match resolved.source {
                Some("items") => tracing::warn!(
                    source = "items",
                    "the login reply's UID and the item guids' UID differ, and the characters' \
                     guids back the item guids; using the item guids'"
                ),
                Some("withheld") => tracing::warn!(
                    source = "none",
                    "the characters' guids name another UID than the login reply's, and no item \
                     vote they back says which; no UID until one does"
                ),
                _ => tracing::warn!(
                    source = "login",
                    "the login reply's UID and the item guids' UID differ, and the characters' \
                     guids do not back the item guids; using the login reply's"
                ),
            }
        }
        resolved.uid
    }

    /// Where [`account_uid`](Self::account_uid) comes from: `login` (the
    /// token response) or `items` (the item guids' vote); `None` with no UID.
    fn uid_source(&self) -> Option<&'static str> {
        let resolved = self.resolved_uid();
        resolved.uid.and(resolved.source)
    }

    /// The UID the captured item guids vote for: what an item's or a
    /// character's own guid is compared against (`change_items`,
    /// `added_avatar`), whatever the login said.
    fn guid_uid(&self) -> Option<u32> {
        if let Some(uid) = self.uid_cache.get() {
            #[cfg(test)]
            assert_eq!(uid, self.item_uid().0, "the cached UID missed a change");
            return uid;
        }
        let uid = self.item_uid().0;
        self.uid_cache.set(Some(uid));
        uid
    }

    /// The UID the item guids vote for (see [`uid_check`](Self::uid_check)),
    /// with the votes by top half: the part of the check that decides.
    fn item_uid(&self) -> (Option<u32>, BTreeMap<u64, usize>) {
        let mut item_tops: BTreeMap<u64, usize> = BTreeMap::new();
        for (_, guid) in self.items.keys() {
            if *guid != 0 {
                *item_tops.entry(guid >> 32).or_default() += 1;
            }
        }
        let total: usize = item_tops.values().sum();
        let uid = item_tops
            .iter()
            .filter(|(top, _)| **top != 0)
            .max_by_key(|(_, n)| **n)
            .filter(|(top, n)| {
                let share = (**n as f64) / (total as f64);
                share >= UID_MAJORITY
                    || (share > UID_BACKED_MAJORITY && self.characters_back_uid(**top))
            })
            .and_then(|(top, _)| u32::try_from(*top).ok());
        (uid, item_tops)
    }

    /// Whether the captured characters' guids say `top` too: at least
    /// [`UID_MAJORITY`] of them, and there are some. A character is always
    /// the account's own, while an artifact or weapon picked up in another
    /// player's world keeps that player's top half: an account that farms in
    /// co-op a lot fell under the items' 90% and exported no UID at all (a
    /// 2026-11-21 log: 5,398 of 6,064 items, every one of 106 characters).
    fn characters_back_uid(&self, top: u64) -> bool {
        let voting = self.characters.values().filter(|avatar| avatar.guid != 0);
        let (agreeing, total) = voting.fold((0usize, 0usize), |(agreeing, total), avatar| {
            (agreeing + usize::from(avatar.guid >> 32 == top), total + 1)
        });
        total > 0 && (agreeing as f64) >= (total as f64) * UID_MAJORITY
    }

    /// The UID the characters' guids name by themselves: the top half
    /// [`Self::characters_back_uid`] holds for, among at least
    /// [`CHARACTERS_CONTRADICT_MIN`] characters. Never the export's UID by
    /// itself; it only keeps a login UID that contradicts it from being
    /// believed ([`Self::resolved_uid`]).
    fn characters_uid(&self) -> Option<u32> {
        let mut tops: BTreeMap<u64, usize> = BTreeMap::new();
        for avatar in self.characters.values().filter(|avatar| avatar.guid != 0) {
            *tops.entry(avatar.guid >> 32).or_default() += 1;
        }
        let total: usize = tops.values().sum();
        if total < CHARACTERS_CONTRADICT_MIN {
            return None;
        }
        tops.into_iter()
            .filter(|(top, _)| *top != 0)
            .find(|(top, _)| self.characters_back_uid(*top))
            .and_then(|(top, _)| u32::try_from(top).ok())
    }

    /// How the account UID is read off the captured item guids, with the
    /// evidence (logged with every export).
    ///
    /// Assumed, not documented: the game mints item guids as
    /// `(uid << 32) + counter` (Grasscutter's `Player::getNextGuid`;
    /// teyvatme-protocol's delete matcher only accepts guid lists of that
    /// shape), so the top half of an item guid would be the UID. Virtual items
    /// carry guid 0 and are skipped. The UID is the top half at least
    /// [`UID_MAJORITY`] of the items share, or more than half of them when
    /// the characters' guids back it ([`Self::characters_back_uid`]); a real
    /// split claims nothing. Character guids never name a UID by themselves.
    /// The check's `uid` is the exported one, which is the login's when its
    /// token response stated it (`source` says which).
    pub fn uid_check(&self) -> good::UidCheck {
        let (_, item_tops) = self.item_uid();
        let mut avatar_tops: BTreeMap<u64, usize> = BTreeMap::new();
        for avatar in self.characters.values() {
            *avatar_tops.entry(avatar.guid >> 32).or_default() += 1;
        }
        let most_first = |tops: &BTreeMap<u64, usize>| {
            let mut list: Vec<(u64, usize)> = tops.iter().map(|(top, n)| (*top, *n)).collect();
            list.sort_by_key(|(top, n)| (std::cmp::Reverse(*n), *top));
            list.truncate(5);
            list
        };

        let total: usize = item_tops.values().sum();
        let best = item_tops
            .iter()
            .filter(|(top, _)| **top != 0)
            .max_by_key(|(_, n)| **n)
            .map(|(top, n)| (*top, *n));
        let agreeing = best.map_or(0, |(_, n)| n);
        // The UID the export carries, and where it came from: the vote's
        // own result only when the login stated none.
        let withheld = (self.resolved_uid().source == Some("withheld"))
            .then(|| "the characters' guids name another UID than the login reply's".to_string());
        good::UidCheck {
            uid: self.account_uid(),
            source: self.uid_source().map(str::to_owned),
            withheld,
            agreeing,
            total,
            item_top_halves: most_first(&item_tops),
            avatar_top_halves: most_first(&avatar_tops),
            strays: best.map_or_else(Vec::new, |(top, _)| self.uid_strays(top)),
        }
    }

    /// The captured items whose guid top half is not `uid`, grouped by top
    /// half, kind and id, most first (at most 100 groups).
    fn uid_strays(&self, uid: u64) -> Vec<good::UidStray> {
        let mut groups: BTreeMap<(u64, &'static str, u32), usize> = BTreeMap::new();
        for ((item_id, guid), item) in &self.items {
            if *guid == 0 || guid >> 32 == uid {
                continue;
            }
            let kind = if item.has_material() {
                "material"
            } else if item.has_equip() && item.equip().has_weapon() {
                "weapon"
            } else if item.has_equip() && item.equip().has_reliquary() {
                "artifact"
            } else if item.has_furniture() {
                "furniture"
            } else {
                "other"
            };
            *groups.entry((guid >> 32, kind, *item_id)).or_default() += 1;
        }
        let mut strays: Vec<good::UidStray> = groups
            .into_iter()
            .map(|((top, kind, item_id), count)| {
                let name = match kind {
                    "material" => self.game_data.get_material(item_id).ok().cloned(),
                    "weapon" => self
                        .game_data
                        .get_weapon(item_id)
                        .ok()
                        .map(|w| w.name.clone()),
                    "artifact" => self
                        .game_data
                        .get_artifact(item_id)
                        .ok()
                        .map(|a| format!("{} {:?}", a.set, a.slot)),
                    _ => None,
                };
                good::UidStray {
                    top,
                    item_id,
                    kind: kind.to_string(),
                    name,
                    count,
                }
            })
            .collect();
        strays.sort_by_key(|stray| std::cmp::Reverse(stray.count));
        strays.truncate(100);
        strays
    }

    /// `gi_player` for the captured data, plus every property value that was
    /// left out of it for failing its range check, as `(id, value)`.
    fn checked_gi_player(&self) -> (Option<good::GiPlayer>, Vec<(u32, u64)>) {
        let mut rejected = Vec::new();
        let player = good::GiPlayer {
            uid: self.account_uid(),
            ar: self.plausible_property(&PROP_ADVENTURE_RANK, &mut rejected),
            ar_exp: self.plausible_property(&PROP_ADVENTURE_EXP, &mut rejected),
            wl: self.plausible_property(&PROP_WORLD_LEVEL, &mut rejected),
            wl_limit: self.plausible_property(&PROP_WORLD_LEVEL_LIMIT, &mut rejected),
            resin: self.plausible_property(&PROP_RESIN, &mut rejected),
            story_keys: self.plausible_property(&PROP_STORY_KEYS, &mut rejected),
            max_stamina: self.plausible_property(&PROP_MAX_STAMINA, &mut rejected),
            game_data: None,
            ..self.profile_fields()
        };
        // Nothing about the account is known: say nothing, rather than send a
        // key that only names the game data.
        if player == good::GiPlayer::default() {
            return (None, rejected);
        }
        let player = good::GiPlayer {
            game_data: self.game_data_sha.clone(),
            ..player
        };
        (Some(player), rejected)
    }

    /// `gi_player`'s profile card fields: the nickname (from the login, or
    /// the card), and from the account's own card the signature (the other
    /// text; "" when there is none, unknown when the nickname isn't), the
    /// name card, the picture and the birthday.
    fn profile_fields(&self) -> good::GiPlayer {
        let own = self.own_profile();
        let nickname = self.nickname.clone().or_else(|| {
            let (card, at) = own?;
            card.texts.get(at?).cloned()
        });
        let signature = own.and_then(|(card, at)| {
            let at = at?;
            let others: Vec<&String> = card
                .texts
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != at)
                .map(|(_, t)| t)
                .collect();
            match others.as_slice() {
                [] => Some(String::new()),
                [one] => Some((*one).clone()),
                _ => None,
            }
        });
        let card = own.map(|(card, _)| card);
        good::GiPlayer {
            nickname,
            signature,
            name_card: card.and_then(|card| card.name_card),
            profile_picture: card.and_then(|card| card.picture).map(|picture| {
                good::GiProfilePicture {
                    id: picture.id,
                    avatar_id: picture.avatar_id,
                    costume_id: picture.costume_id,
                    frame_id: picture.frame_id,
                }
            }),
            birthday: card
                .and_then(|card| card.birthday)
                .map(|(month, day)| good::GiBirthday { month, day }),
            ..Default::default()
        }
    }

    /// What the captured data says about the account: `gi_player`.
    pub fn gi_player(&self) -> Option<good::GiPlayer> {
        self.checked_gi_player().0
    }

    /// `gi_tasks` as the export writes it at `now_secs`, for the apps' Today
    /// card. `None` when none of it was captured.
    pub fn gi_tasks(&self, now_secs: u64) -> Option<good::GiTasks> {
        self.export_tasks(now_secs)
    }

    /// Anecdotes recorded in the Travel Accounts book (finished at least
    /// once, or state 3), for the apps' tiles. `None` until the book was
    /// captured.
    pub fn recorded_anecdotes(&self) -> Option<usize> {
        let book = self.anecdotes.as_ref()?;
        Some(
            book.anecdotes
                .iter()
                .filter(|entry| entry.finish_count > 0 || entry.state == 3)
                .count(),
        )
    }

    /// The held account as the session hand-over carries it (see
    /// `crate::handover`): everything a login filled in, so the next
    /// process applies the connection's changes to the same state.
    pub fn handover(&self) -> PlayerHandover {
        PlayerHandover {
            achievements: self.achievements.clone(),
            characters: self
                .characters
                .iter()
                .filter_map(|(id, info)| Some((*id, proto_b64(info)?)))
                .collect(),
            items: self
                .items
                .iter()
                .filter_map(|((id, guid), item)| Some((*id, *guid, proto_b64(item)?)))
                .collect(),
            properties: self.properties.clone(),
            anecdotes: self.anecdotes.clone(),
            routine: self.routine.clone(),
            character_equip_guid_map: self.character_equip_guid_map.clone(),
            clock_secs: self.clock_secs,
            pending_resin: self.pending_resin.clone(),
            nickname: self.nickname.clone(),
            profiles: self.profiles.clone(),
            spincrystals: self.spincrystals.clone(),
            collections: self.collections.clone(),
            exploration: self.exploration.clone(),
            endgame: self.endgame.clone(),
            commission_reward: self.commission_reward.clone(),
            login_uid: self.login_uid,
            chests: self.chests.clone(),
            objects: self.objects.clone(),
            client_version: self.client_version.clone(),
        }
    }

    /// Take the account another process handed over, in place of whatever
    /// this one holds (nothing, at start). An item or character that does
    /// not read back is left out and counted in the answer.
    pub fn resume(&mut self, handover: PlayerHandover) -> usize {
        let mut unreadable = 0;
        self.achievements = handover.achievements;
        self.characters = handover
            .characters
            .into_iter()
            .filter_map(|(id, bytes)| match proto_from_b64::<AvatarInfo>(&bytes) {
                Some(info) => Some((id, info)),
                None => {
                    unreadable += 1;
                    None
                }
            })
            .collect();
        self.items = handover
            .items
            .into_iter()
            .filter_map(|(id, guid, bytes)| match proto_from_b64::<Item>(&bytes) {
                Some(item) => Some(((id, guid), item)),
                None => {
                    unreadable += 1;
                    None
                }
            })
            .collect();
        self.uid_cache.set(None);
        self.login_uid = handover.login_uid;
        self.uid_disagreement.set(None);
        self.properties = handover.properties;
        self.anecdotes = handover.anecdotes;
        self.routine = handover.routine;
        self.character_equip_guid_map = handover.character_equip_guid_map;
        self.clock_secs = handover.clock_secs;
        self.pending_resin = handover.pending_resin;
        self.nickname = handover.nickname;
        self.profiles = handover.profiles;
        self.spincrystals = handover.spincrystals;
        self.collections = handover.collections;
        self.exploration = handover.exploration;
        self.endgame = handover.endgame;
        self.commission_reward = handover.commission_reward;
        // The world's owner came with the exploration state: unknown, and
        // nothing is recorded until the scene requests say (contract rule 4).
        self.chests = handover.chests.resumed(self.world_known());
        self.objects = handover.objects;
        self.client_version = handover.client_version;
        unreadable
    }

    /// Which of the login's parts are held: the apps' snapshot timing waits
    /// for the login's whole burst only while one is missing.
    pub fn login_parts(&self) -> LoginParts {
        LoginParts {
            items: !self.items.is_empty(),
            characters: !self.characters.is_empty(),
            achievements: !self.achievements.is_empty(),
            world: self.world_known(),
            commissions: self.routine.commissions.is_some(),
            anecdotes: self.anecdotes.is_some(),
            exploration: self.exploration.explore.is_some(),
        }
    }

    /// Items held, of every kind (what a full send is measured against).
    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    /// How much of each class is held, for the apps' captured-account tiles:
    /// read from what is held rather than built from an export, so it is
    /// cheap enough to refresh after every change. Characters count only
    /// owned avatars, excluding TPS placeholders, just like the export.
    /// An export can still come out lower (unknown keys or export minimums).
    pub fn held_counts(&self) -> ExportCounts {
        let tps_avatar_ids = tps_avatar_ids(&self.game_data);
        let mut counts = ExportCounts {
            characters: self
                .characters
                .values()
                .filter(|avatar| {
                    avatar.avatar_type == AVATAR_TYPE_FORMAL
                        && !tps_avatar_ids.contains(&avatar.avatar_id)
                })
                .count(),
            achievements: self
                .achievements
                .values()
                .filter(|achievement| achievement_completed(achievement))
                .count(),
            ..ExportCounts::default()
        };
        for item in self.items.values() {
            if item.has_material() {
                if item.material().count > 0 {
                    counts.materials += 1;
                }
            } else if item.has_equip() && item.equip().has_weapon() {
                counts.weapons += 1;
            } else if item.has_equip() && item.equip().has_reliquary() {
                counts.artifacts += 1;
            }
        }
        counts
    }

    /// The tracker export at `now_ms`, what it left out, and its keyed form,
    /// for live sync (`live.rs`): every item with its guid.
    ///
    /// Without the parts the user does not share ([`Self::set_sharing`]):
    /// they are taken out here, before anything is keyed or sent, so neither
    /// a snapshot nor a live batch ever holds them.
    pub fn live_export(&self, now_ms: u64) -> (good::Good, ExportReport, crate::delta::Keyed) {
        let (mut good, report) = self.export_at(&ExportSettings::for_tracker(), now_ms);
        self.sharing.strip(&mut good);
        let keyed = self.keyed(&good);
        (good, report, keyed)
    }

    /// `good` keyed for live sync, each weapon's rarity (a delete's hint,
    /// which GOOD's weapon has no field for) read from the items held.
    pub fn keyed(&self, good: &good::Good) -> crate::delta::Keyed {
        let rarities: HashMap<u64, u32> = self
            .items
            .values()
            .filter(|item| item.has_equip() && item.equip().has_weapon())
            .filter_map(|item| {
                let weapon = self.game_data.get_weapon(item.item_id).ok()?;
                Some((item.guid, weapon.rarity))
            })
            .collect();
        crate::delta::Keyed::of(good, |guid| {
            guid.parse::<u64>()
                .ok()
                .and_then(|guid| rarities.get(&guid).copied())
        })
    }

    /// Build the GOOD export and report what had to be left out of it.
    ///
    /// Callers with a UI should surface [`ExportReport::summary`]: a snapshot
    /// that silently omits entities the baked-in game data does not know about
    /// looks exactly like a snapshot of an account that never owned them. The
    /// degraded-field half of the report is logged here rather than returned to
    /// the UI — see [`ExportReport`] for why those must not raise an error.
    pub fn export_genshin_optimizer_with_report(
        &self,
        settings: &ExportSettings,
    ) -> Result<(String, ExportReport)> {
        // An empty roster or bag is a login caught halfway, never the
        // account: written out it would erase the tracker's characters.
        if let Some(missing) = self.missing_for(settings) {
            anyhow::bail!("this login's {missing} have not been captured yet");
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let (good, report) = self.export_at(settings, now_ms);

        let json = serde_json::to_string(&good)?;
        tracing::trace!("{json}");
        Ok((json, report))
    }

    /// The export as it would have been made at `now_ms` (epoch milliseconds):
    /// its `timestamp`, and the "now" that achievement and character times
    /// are checked against. `--replay-export` passes the recording's time.
    pub fn export_at(&self, settings: &ExportSettings, now_ms: u64) -> (good::Good, ExportReport) {
        let mut report = ExportReport::default();
        let good = self.build_good(settings, &mut report, now_ms);
        report.counts = ExportCounts::of(&good);

        if report.has_degradations() {
            tracing::debug!(
                "export kept defaults for some fields: {}",
                report.degraded_summary()
            );
        }
        (good, report)
    }

    /// The export, stamped `now_ms` (epoch milliseconds).
    fn build_good(
        &self,
        settings: &ExportSettings,
        report: &mut ExportReport,
        now_ms: u64,
    ) -> good::Good {
        let (gi_player, rejected) = self.checked_gi_player();
        if !rejected.is_empty() {
            tracing::warn!(
                ?rejected,
                "player properties outside their plausible range were left out of gi_player"
            );
        }
        // The name and the signature are the player's own text: their
        // lengths only, so a shared log doesn't carry them.
        let logged = gi_player.as_ref().map(|player| good::GiPlayer {
            nickname: player
                .nickname
                .as_ref()
                .map(|n| format!("<{} chars>", n.chars().count())),
            signature: player
                .signature
                .as_ref()
                .map(|s| format!("<{} chars>", s.chars().count())),
            ..player.clone()
        });
        tracing::info!(gi_player = ?logged, "account values for this export");
        let uid_check = self.uid_check();
        match uid_check.uid {
            Some(uid) => tracing::info!(
                uid,
                source = uid_check.source.as_deref().unwrap_or("?"),
                agreeing = uid_check.agreeing,
                total = uid_check.total,
                items = ?uid_check.item_top_halves,
                avatars = ?uid_check.avatar_top_halves,
                strays = ?uid_check
                    .strays
                    .iter()
                    .map(|s| format!(
                        "{}x {} {} {} (top {})",
                        s.count,
                        s.kind,
                        s.item_id,
                        s.name.as_deref().unwrap_or("?"),
                        s.top
                    ))
                    .collect::<Vec<_>>(),
                "account UID for this export (source: login = the token response, items = the item guids)"
            ),
            // Withheld: the login stated one, the characters name another.
            None if uid_check.withheld.is_some() => tracing::info!(
                agreeing = uid_check.agreeing,
                total = uid_check.total,
                items = ?uid_check.item_top_halves,
                avatars = ?uid_check.avatar_top_halves,
                "no account UID: withheld; the login stated one and the characters' guids name another, with no item vote they back"
            ),
            None => tracing::info!(
                agreeing = uid_check.agreeing,
                total = uid_check.total,
                items = ?uid_check.item_top_halves,
                avatars = ?uid_check.avatar_top_halves,
                "no account UID: the login stated none and the item guids' top halves don't agree enough"
            ),
        }

        let mut good = good::Good {
            format: "GOOD".to_string(),
            version: 3,
            // What wrote the file. Irminsul's files say "Irminsul"; readers
            // take any name (the tracker stores it, nothing branches on it).
            source: "Teyvat.me".to_string(),
            // Which Leyline this is: on every export, Save/Copy and upload.
            leyline: crate::LEYLINE_VERSION,
            characters: Vec::new(),
            artifacts: Vec::new(),
            weapons: Vec::new(),
            materials: HashMap::new(),
            // Omitted, not empty, when nothing was captured. `Some(vec![])`
            // asserts "this account has completed no achievements", which the
            // tracker then records as fact. Since every handshake now clears
            // captured data and achievements only arrive when the player opens
            // the achievement menu, an export triggered after a mid-session
            // reconnect (co-op, a server hop) would otherwise upload a zero
            // where the truth is simply "not seen this session". The field is
            // `skip_serializing_if = "Option::is_none"`, so `None` leaves it out
            // of the JSON entirely and the backend keeps what it already had.
            gi_achievements: match self.export_achievements() {
                Ok(ids) if !ids.is_empty() => Some(ids),
                Ok(_) => None,
                Err(e) => {
                    tracing::warn!("could not collect achievements for the export: {e}");
                    None
                }
            },
            timestamp: Some(now_ms),
            gi_player,
            // Omitted when empty, for the same reason as `gi_achievements`.
            gi_achievement_times: Some(self.export_achievement_times(now_ms / 1000))
                .filter(|times| !times.is_empty()),
            // Filled in with the characters below.
            gi_characters: None,
            // Omitted when the book was not captured, like the keys above.
            gi_anecdotes: self.export_anecdotes(now_ms / 1000),
            // Set by the tracker upload (`live.rs`), never here.
            gi_capture: None,
            // Omitted when nothing of it was captured, like the keys above.
            gi_tasks: self.export_tasks(now_ms / 1000),
            gi_collections: self.export_collections(),
            gi_achievement_progress: self.export_achievement_progress(),
            gi_achievement_counts: self.export_achievement_counts(),
            gi_events: self.export_events(),
            gi_teapot: self.export_teapot(),
            gi_miliastra: self.export_miliastra(),
            gi_wardrobe: self.export_wardrobe(),
            gi_exploration: self.export_exploration(),
            gi_endgame: self.export_endgame(),
            // Tracker uploads only.
            gi_chests: if settings.chests {
                self.export_chests()
            } else {
                None
            },
            gi_objects: if settings.chests {
                self.export_objects()
            } else {
                None
            },
            gi_off: None,
        };

        if settings.include_characters {
            let exported = self.exported_characters(settings, report);
            good.gi_characters = self.export_character_extras(&exported, now_ms / 1000);
            good.characters = exported
                .into_iter()
                .map(|(character, _)| character)
                .collect();
        }

        if settings.include_artifacts {
            let artifacts = self.export_genshin_optimizer_artifacts(settings, report);
            good.artifacts = if settings.fake_initialize_4th_line {
                fake_uninitialized_4th_line(artifacts)
            } else {
                artifacts
            };
        }

        if settings.include_weapons {
            good.weapons = self.export_genshin_optimizer_weapons(settings, report);
        }

        if settings.include_materials {
            good.materials = self.export_genshin_optimizer_materials(report);
        }

        good
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn export_genshin_optimizer_characters(
        &self,
        settings: &ExportSettings,
        report: &mut ExportReport,
    ) -> Vec<good::Character> {
        self.exported_characters(settings, report)
            .into_iter()
            .map(|(character, _)| character)
            .collect()
    }

    /// The GOOD characters, each with the captured avatar it was built from.
    fn exported_characters(
        &self,
        settings: &ExportSettings,
        report: &mut ExportReport,
    ) -> Vec<(good::Character, &AvatarInfo)> {
        // TPS avatars are not normal characters and are excluded from export.
        let tps_avatar_ids = tps_avatar_ids(&self.game_data);
        // Avatars left out without a warning of their own (wrong type,
        // placeholder, below the export minimums) and Travelers whose element
        // could not be read, so one log line accounts for the whole roster.
        let mut left_out: Vec<String> = Vec::new();
        let describe = |avatar_id: u32| match self.game_data.get_character(avatar_id) {
            Ok(name) => format!("{avatar_id} {name}"),
            Err(_) => avatar_id.to_string(),
        };

        let exported: Vec<_> = self
            .characters
            .values()
            .filter_map(|character| {
                if character.avatar_type != AVATAR_TYPE_FORMAL {
                    left_out.push(format!(
                        "{} (avatar type {})",
                        describe(character.avatar_id),
                        character.avatar_type
                    ));
                    return None;
                }
                if tps_avatar_ids.contains(&character.avatar_id) {
                    left_out.push(format!("{} (placeholder)", describe(character.avatar_id)));
                    return None;
                }

                let Ok(name) = self.game_data.get_character(character.avatar_id) else {
                    tracing::warn!(
                        avatar_id = character.avatar_id,
                        "no game data for avatar; dropping it from the export"
                    );
                    report.record_dropped("unknown_character");
                    return None;
                };

                // Fabricating a level for a character whose level is unknown
                // would inject wrong data into permanent snapshot history, so
                // the character is still dropped — but no longer in silence.
                let Some(level_prop) = character.prop_map.get(&4001) else {
                    tracing::warn!(
                        avatar_id = character.avatar_id,
                        "avatar has no level (prop 4001); dropping it from the export"
                    );
                    report.record_dropped("character_missing_level");
                    return None;
                };
                let Some(level) = validated_avatar_prop(level_prop, CHARACTER_LEVEL_RANGE) else {
                    tracing::warn!(
                        avatar_id = character.avatar_id,
                        val = level_prop.val,
                        decoded = ?teyvatme_protocol::prop_value_any(level_prop),
                        "avatar level out of range; dropping it from the export"
                    );
                    report.record_dropped("character_invalid_level");
                    return None;
                };

                let Some(ascension_prop) = character.prop_map.get(&1002) else {
                    tracing::warn!(
                        avatar_id = character.avatar_id,
                        "avatar has no ascension (prop 1002); dropping it from the export"
                    );
                    report.record_dropped("character_missing_ascension");
                    return None;
                };
                let Some(ascension) =
                    validated_avatar_prop(ascension_prop, CHARACTER_ASCENSION_RANGE)
                else {
                    tracing::warn!(
                        avatar_id = character.avatar_id,
                        val = ascension_prop.val,
                        decoded = ?teyvatme_protocol::prop_value_any(ascension_prop),
                        "avatar ascension out of range; dropping it from the export"
                    );
                    report.record_dropped("character_invalid_ascension");
                    return None;
                };

                let constellation = character.talent_id_list.len() as u32;

                let mut auto = 1;
                let mut skill = 1;
                let mut burst = 1;
                let mut element = None;

                for (id, level) in &character.skill_level_map {
                    let Ok(ty) = self.game_data.get_skill_type(*id) else {
                        // Not fatal, and usually not even a gap: the wire
                        // `skill_level_map` is the depot's whole `skills` list
                        // plus `energySkill`, while `teyvatme-game-data` only
                        // indexes depot slots 0 and 1 plus the energy skill. So
                        // slot 2 — the alternate sprint that only Kamisato
                        // Ayaka and Mona have — always misses. Degraded, never
                        // dropped: the talent simply keeps its default level,
                        // and a genuinely new character after a version bump is
                        // already caught by `unknown_character`.
                        tracing::debug!(skill_id = *id, "no game data for skill; ignoring it");
                        report.record_degraded("unknown_skill");
                        continue;
                    };
                    match ty {
                        SkillType::Auto => auto = *level,
                        SkillType::Skill => skill = *level,
                        SkillType::Burst => {
                            burst = *level;
                            element = self.game_data.get_skill_element(*id).ok().copied();
                        }
                    }
                }

                if level < settings.min_character_level
                    || ascension < settings.min_character_ascension
                    || constellation < settings.min_character_constellation
                {
                    left_out.push(format!(
                        "{} (below the export minimums: level {level}, A{ascension}, C{constellation})",
                        describe(character.avatar_id)
                    ));
                    return None;
                }

                // The Traveler is the only character that can change elements.
                // The GOOD format lets you optionally suffix the Traveler's
                // name with their element (e.g. `TravelerCryo`).
                let mut key = good::to_good_key(name);
                if key == good::TRAVELER_KEY {
                    match element {
                        Some(element) => key.push_str(element.as_ref()),
                        None => left_out.push(format!(
                            "{} exported as plain Traveler (no burst element)",
                            describe(character.avatar_id)
                        )),
                    }
                }

                Some((
                    good::Character {
                        key,
                        level,
                        constellation,
                        ascension,
                        talent: good::TalentLevel { auto, skill, burst },
                    },
                    character,
                ))
            })
            .collect();

        tracing::info!(
            captured = self.characters.len(),
            exported = exported.len(),
            left_out = ?left_out,
            "character export"
        );
        exported
    }

    /// `gi_characters` for the characters the export holds: friendship and
    /// when each was obtained.
    ///
    /// Both come from `AvatarInfo` fields (`fetter_info.exp_level`, field 12 ->
    /// 2, and `born_time`, field 23) whose numbers are carried over from
    /// Grasscutter's 3.x protos and are not verified on 7.1 traffic, so each
    /// value is plausibility-checked, and a field most characters fail is taken
    /// to be read from the wrong place and left out for everyone. One INFO line
    /// per export says how each field fared, so a real login shows whether the
    /// numbers hold.
    fn export_character_extras(
        &self,
        exported: &[(good::Character, &AvatarInfo)],
        now_secs: u64,
    ) -> Option<BTreeMap<String, good::GiCharacter>> {
        if exported.is_empty() {
            return None;
        }

        let mut friendship = FieldTally::default();
        let mut obtained_at = FieldTally::default();
        let mut exp = FieldTally::default();
        let mut friendship_exp = FieldTally::default();
        let mut extras: BTreeMap<String, good::GiCharacter> = BTreeMap::new();
        for (character, avatar) in exported {
            let level = avatar
                .fetter_info
                .as_ref()
                .map_or(0, |fetter| fetter.exp_level);
            let born = avatar.born_time;
            let character_exp = avatar
                .prop_map
                .get(&PROP_CHARACTER_EXP)
                .and_then(teyvatme_protocol::prop_value_any)
                .and_then(|raw| u32::try_from(raw).ok());
            let fetter_exp = avatar
                .fetter_info
                .as_ref()
                .map_or(0, |fetter| fetter.exp_number);
            extras.insert(
                character.key.clone(),
                good::GiCharacter {
                    friendship: friendship.check(
                        &character.key,
                        level,
                        FRIENDSHIP_RANGE.contains(&level),
                    ),
                    obtained_at: obtained_at.check(
                        &character.key,
                        born,
                        plausible_time(u64::from(born), now_secs),
                    ),
                    exp: character_exp
                        .and_then(|raw| exp.check(&character.key, raw, raw <= MAX_CHARACTER_EXP)),
                    // Only beside a friendship level (the Traveler has none).
                    friendship_exp: FRIENDSHIP_RANGE
                        .contains(&level)
                        .then(|| {
                            friendship_exp.check(
                                &character.key,
                                fetter_exp,
                                fetter_exp <= MAX_FRIENDSHIP_EXP,
                            )
                        })
                        .flatten(),
                },
            );
        }

        let keep_friendship = friendship.trusted();
        let keep_obtained_at = obtained_at.trusted();
        let keep_exp = exp.trusted();
        let keep_friendship_exp = keep_friendship && friendship_exp.trusted();
        for extra in extras.values_mut() {
            if !keep_friendship {
                extra.friendship = None;
            }
            if !keep_obtained_at {
                extra.obtained_at = None;
            }
            if !keep_exp {
                extra.exp = None;
            }
            if !keep_friendship_exp {
                extra.friendship_exp = None;
            }
        }
        extras.retain(|_, extra| *extra != good::GiCharacter::default());

        let sample = extras
            .iter()
            .next()
            .map(|(key, extra)| describe_character_extras(key, extra))
            .unwrap_or_else(|| "none".to_string());
        tracing::info!(
            "character extras: {}, {}, {}, {}; sample {sample}",
            friendship.describe("friendship"),
            obtained_at.describe("obtainedAt"),
            exp.describe("exp"),
            friendship_exp.describe("friendshipExp"),
        );

        (!extras.is_empty()).then_some(extras)
    }

    pub fn round(property: Property, value: f32) -> f32 {
        // The game rounds percentages to 0.1 and non percentages to whole numbers.
        if property.is_percentage() {
            (value * 10.).round() / 10.
        } else {
            value.round()
        }
    }

    /// GOOD key of the character holding `guid`, or `""` when nothing does.
    fn equipped_location(&self, guid: u64, report: &mut ExportReport) -> String {
        let Some(avatar_id) = self.character_equip_guid_map.get(&guid) else {
            return String::new();
        };
        let Ok(name) = self.game_data.get_character(*avatar_id) else {
            // The gear is equipped, but it will export as unequipped.
            tracing::debug!(
                avatar_id = *avatar_id,
                "no game data for the avatar holding this item; exporting it as unequipped"
            );
            report.record_degraded("unknown_equip_location");
            return String::new();
        };
        good::to_good_key(name)
    }

    pub fn export_genshin_optimizer_artifacts(
        &self,
        settings: &ExportSettings,
        report: &mut ExportReport,
    ) -> Vec<good::Artifact> {
        self.items
            .values()
            .filter_map(|item| {
                if !item.has_equip() {
                    return None;
                }
                let equip = item.equip();
                if !equip.has_reliquary() {
                    return None;
                }

                let location = self.equipped_location(item.guid, report);
                let Ok(artifact_data) = self.game_data.get_artifact(item.item_id) else {
                    tracing::warn!(
                        item_id = item.item_id,
                        "no game data for artifact; dropping it from the export"
                    );
                    report.record_dropped("unknown_artifact");
                    return None;
                };
                let artifact = equip.reliquary();

                let mut substats: IndexMap<Property, (f32, f32)> = IndexMap::new();
                // Counted here rather than from `append_prop_id_list.len()` so
                // that `total_rolls` can never contradict `substats`.
                let mut total_rolls = 0u32;
                // `gi_rolls`: a (line, tier) digit pair per roll, kept only
                // while every roll is known (all or nothing: an unknown id
                // shrinks `total_rolls`, so the length cannot tell).
                let mut rolls = Some(String::with_capacity(
                    2 * artifact.append_prop_id_list.len(),
                ));
                for substat_id in artifact.append_prop_id_list.iter() {
                    let Ok(substat) = self.game_data.get_affix(*substat_id) else {
                        tracing::warn!(
                            affix_id = *substat_id,
                            item_id = item.item_id,
                            "no game data for artifact affix; the substat is omitted"
                        );
                        report.record_dropped("unknown_affix");
                        rolls = None;
                        continue;
                    };
                    total_rolls += 1;
                    let line = substats.get_index_of(&substat.property);
                    let entry = substats
                        .entry(substat.property)
                        .or_insert((0., substat.value as f32));
                    entry.0 += substat.value as f32;
                    if let Some(text) = &mut rolls {
                        let line = line.unwrap_or(substats.len() - 1);
                        // A roll of another rarity's group (`<group>NNT`,
                        // group 501 for a 5★) is not this artifact's: its
                        // tier would be ranked on the wrong table.
                        let own_rarity = *substat_id / 100_000 == artifact_data.rarity;
                        match self.game_data.roll_tier(*substat_id) {
                            Some(tier @ 1..=9) if line <= 9 && own_rarity => {
                                text.push(char::from(b'0' + line as u8));
                                text.push(char::from(b'0' + tier));
                            }
                            _ => rolls = None,
                        }
                    }
                }
                let gi_rolls = rolls.filter(|text| !text.is_empty());
                let substats = substats
                    .into_iter()
                    .map(|(property, (value, initial_value))| good::Substat {
                        key: property.good_name().to_string(),
                        value: Self::round(property, value),
                        initial_value: Self::round(property, initial_value),
                    })
                    .collect();
                let unactivated_substats = artifact
                    .unactivated_prop_id_list
                    .iter()
                    .filter_map(|substat_id| {
                        let Ok(substat) = self.game_data.get_affix(*substat_id) else {
                            tracing::warn!(
                                affix_id = *substat_id,
                                item_id = item.item_id,
                                "no game data for unactivated affix; the substat is omitted"
                            );
                            report.record_dropped("unknown_affix");
                            return None;
                        };
                        Some(good::Substat {
                            key: substat.property.good_name().to_string(),
                            value: Self::round(substat.property, substat.value as f32),
                            initial_value: Self::round(substat.property, substat.value as f32),
                        })
                    })
                    .collect();

                let Some(level) = artifact_export_level(artifact.level) else {
                    tracing::warn!(
                        item_id = item.item_id,
                        guid = item.guid,
                        "artifact reports level 0; dropping it from the export"
                    );
                    report.record_dropped("invalid_artifact_level");
                    return None;
                };
                let rarity = artifact_data.rarity;
                let astral_mark = artifact.starred;
                let elixir_crafted = !artifact.elixer_choices.is_empty();
                let Ok(main_stat) = self.game_data.get_property(artifact.main_prop_id) else {
                    tracing::warn!(
                        main_prop_id = artifact.main_prop_id,
                        item_id = item.item_id,
                        "no game data for artifact main stat; dropping it from the export"
                    );
                    report.record_dropped("unknown_artifact_main_stat");
                    return None;
                };
                let main_stat_key = main_stat.good_name().to_string();

                if level < settings.min_artifact_level || rarity < settings.min_artifact_rarity {
                    return None;
                }

                Some(good::Artifact {
                    set_key: good::to_good_key(&artifact_data.set),
                    slot_key: artifact_data.slot.good_name().to_string(),
                    level,
                    rarity,
                    main_stat_key,
                    location,
                    lock: equip.is_locked,
                    substats,
                    total_rolls,
                    astral_mark,
                    elixir_crafted,
                    unactivated_substats,
                    // Every export, not only tracker uploads.
                    gi_rolls,
                    gi_guid: (settings.item_guids && item.guid != 0).then(|| item.guid.to_string()),
                    // Beside the guid it belongs to.
                    gi_exp: (settings.item_guids && item.guid != 0)
                        .then_some(equip.reliquary().exp)
                        .filter(|exp| *exp <= MAX_ITEM_EXP),
                })
            })
            .collect()
    }

    pub fn export_genshin_optimizer_weapons(
        &self,
        settings: &ExportSettings,
        report: &mut ExportReport,
    ) -> Vec<good::Weapon> {
        self.items
            .values()
            .filter_map(|item| {
                if !item.has_equip() {
                    return None;
                }
                let equip = item.equip();
                if !equip.has_weapon() {
                    return None;
                }

                let location = self.equipped_location(item.guid, report);
                let Ok(weapon_data) = self.game_data.get_weapon(item.item_id) else {
                    tracing::warn!(
                        item_id = item.item_id,
                        "no game data for weapon; dropping it from the export"
                    );
                    report.record_dropped("unknown_weapon");
                    return None;
                };
                let weapon = equip.weapon();
                let refinement = weapon
                    .affix_map
                    .values()
                    .cloned()
                    .next()
                    .unwrap_or_default()
                    + 1;

                let level = weapon.level;
                let ascension = weapon.promote_level;

                // A real weapon is level 1 or more, so 0 is a `Weapon` that
                // left out its level (the proto3 default). The Genshin
                // Optimizer minimum, 1 or more, used to drop it in silence; the
                // tracker's is 0, so drop it here and count it, rather than
                // upload a level no weapon has.
                if level == 0 {
                    tracing::warn!(
                        item_id = item.item_id,
                        guid = item.guid,
                        "weapon reports level 0; dropping it from the export"
                    );
                    report.record_dropped("invalid_weapon_level");
                    return None;
                }

                if level < settings.min_weapon_level
                    || refinement < settings.min_weapon_refinement
                    || ascension < settings.min_weapon_ascension
                    || weapon_data.rarity < settings.min_weapon_rarity
                {
                    return None;
                }

                Some(good::Weapon {
                    key: good::to_good_key(&weapon_data.name),
                    level,
                    ascension,
                    refinement,
                    location,
                    lock: equip.is_locked,
                    gi_guid: (settings.item_guids && item.guid != 0).then(|| item.guid.to_string()),
                    // Beside the guid it belongs to.
                    gi_exp: (settings.item_guids && item.guid != 0)
                        .then_some(equip.weapon().exp)
                        .filter(|exp| *exp <= MAX_ITEM_EXP),
                })
            })
            .collect()
    }

    pub fn export_genshin_optimizer_materials(
        &self,
        report: &mut ExportReport,
    ) -> HashMap<String, u32> {
        let mut totals: HashMap<String, MaterialTotal> = HashMap::new();

        for item in self.items.values() {
            if !item.has_material() {
                continue;
            }

            // A zero count carries no information: absent and 0 mean the same
            // thing in GOOD. Skipping them keeps the virtual, guid-0 entries
            // that stopped colliding when `items` was re-keyed by
            // `(item_id, guid)` — Character EXP (101), Adventure EXP (102),
            // Companionship EXP (105), Story Key (107) — from minting empty
            // rows (and permanent dictionary entries) on the tracker for
            // materials nobody holds. A real, non-zero Story Key count still
            // exports.
            let count = item.material().count;
            if count == 0 {
                continue;
            }

            let Ok(name) = self.game_data.get_material(item.item_id) else {
                tracing::warn!(
                    item_id = item.item_id,
                    "no game data for material; dropping it from the export"
                );
                report.record_dropped("unknown_material");
                continue;
            };

            match merge_material(&mut totals, good::to_good_key(name), item.item_id, count) {
                MaterialMerge::Merged => {}
                MaterialMerge::MergedColliding { first_item_id } => {
                    // Debug, not warn: this fires dozens of times per export
                    // (13 ids share "Domain Reliquary: Tier I" alone), it is not
                    // actionable without a curated id -> GOOD key table, and
                    // most collisions are between variants of the same item,
                    // where summing is what the user wants anyway. The count
                    // still reaches the export report below, so the inflation is
                    // reported once instead of drowning the log.
                    tracing::debug!(
                        item_id = item.item_id,
                        first_item_id,
                        name,
                        "two different item ids share this GOOD key; the exported count is their \
                         sum and over-reports whichever one is the real inventory item"
                    );
                    report.record_degraded("merged_material_ids");
                }
                MaterialMerge::NoKey => {
                    tracing::debug!(
                        item_id = item.item_id,
                        "material name has no GOOD key; dropping it from the export"
                    );
                    report.record_dropped("unnamed_material");
                }
            }
        }

        let mut materials: HashMap<String, u32> = totals
            .into_iter()
            .map(|(key, total)| (key, total.count))
            .collect();

        // Currencies are reported both as (guid 0) items and as player
        // properties. The property is the authoritative source, so this pass
        // runs last and overwrites rather than merges.
        for (prop_id, key) in EXPORTED_CURRENCY_PROPERTIES {
            let Some(value) = self.properties.get(&prop_id) else {
                continue;
            };
            let count = clamp_material_count(*value);
            if u64::from(count) != *value {
                tracing::warn!(
                    prop_id,
                    value = *value,
                    "currency does not fit a GOOD material count; saturating"
                );
                report.record_dropped("saturated_currency");
            }
            materials.insert(key.to_string(), count);
        }

        materials
    }
}

#[cfg(test)]
mod tests {
    use teyvatme_protocol::RecordsMessage;
    use teyvatme_protocol::r#gen::protos::Material;

    use super::*;

    fn material_item(item_id: u32, guid: u64, count: u32) -> Item {
        let mut item = Item::new();
        item.item_id = item_id;
        item.guid = guid;
        item.set_material(Material {
            count,
            ..Default::default()
        });
        item
    }

    fn avatar(avatar_id: u32, equip_guids: &[u64]) -> AvatarInfo {
        let mut avatar = AvatarInfo::new();
        avatar.avatar_id = avatar_id;
        avatar.avatar_type = 1;
        avatar.equip_guid_list = equip_guids.to_vec();
        avatar
    }

    fn player_data() -> PlayerData {
        // An empty database: every game data lookup misses, which is exactly the
        // post-version-bump case the export report exists for.
        PlayerData::new(AnimeGameData::new())
    }

    #[test]
    fn a_handed_over_account_exports_the_same() {
        let mut data = player_data();
        data.process_items(&[
            material_item(106, 0, 160),
            material_item(104001, 1, 3),
            material_item(104003, 7, 12),
        ]);
        data.process_characters(&[avatar(10000021, &[1, 2]), avatar(10000022, &[3])]);
        data.process_achievements(&[Achievement {
            id: 80001,
            status: 3,
            finish_timestamp: Some(1_700_000_000),
            progress: Some((1, 1)),
        }]);
        data.process_anecdotes(&AnecdoteData {
            anecdotes: Vec::new(),
            unlocked_areas: vec![1, 2],
            reward: None,
            wish: None,
        });
        data.process_routine(RoutinePart::Commissions(DailyCommissions {
            total: 4,
            finished: Some(2),
        }));
        let (before, _) = data.export_at(&ExportSettings::for_tracker(), 1_700_000_000_000);

        let handover = data.handover();
        assert_eq!(handover.counts(), (3, 2));
        let json = serde_json::to_vec(&handover).unwrap();
        let back: PlayerHandover = serde_json::from_slice(&json).unwrap();
        assert_eq!(back, handover);

        let mut resumed = player_data();
        assert_eq!(resumed.resume(back), 0);
        assert_eq!(resumed.login_parts(), data.login_parts());
        let (after, _) = resumed.export_at(&ExportSettings::for_tracker(), 1_700_000_000_000);
        assert_eq!(
            serde_json::to_value(&after).unwrap(),
            serde_json::to_value(&before).unwrap()
        );
        assert_eq!(
            resumed.character_equip_guid_map,
            data.character_equip_guid_map
        );
    }

    #[test]
    fn the_login_parts_are_held_one_message_at_a_time() {
        let mut data = player_data();
        let parts = data.login_parts();
        assert!(!parts.complete());
        assert_eq!(
            parts.missing(),
            vec![
                "items",
                "characters",
                "achievements",
                "world",
                "commissions",
                "anecdotes",
                "exploration"
            ]
        );
        data.process_anecdotes(&AnecdoteData {
            anecdotes: Vec::new(),
            unlocked_areas: Vec::new(),
            reward: None,
            wish: None,
        });
        data.process_routine(RoutinePart::Commissions(DailyCommissions {
            total: 4,
            finished: Some(4),
        }));
        let parts = data.login_parts();
        assert!(parts.anecdotes && parts.commissions && !parts.complete());
        assert_eq!(
            parts.missing(),
            vec![
                "items",
                "characters",
                "achievements",
                "world",
                "exploration"
            ]
        );
        // A new login clears them with the rest.
        data.reset();
        assert_eq!(data.login_parts(), LoginParts::default());
        // The checklist itself.
        let complete = LoginParts {
            items: true,
            characters: true,
            achievements: true,
            world: true,
            commissions: true,
            anecdotes: true,
            exploration: true,
        };
        assert!(complete.complete());
        assert!(complete.missing().is_empty());
    }

    /// A hand-built game-data database: the inside of each map as a JSON
    /// fragment, every one left out empty.
    ///
    /// `AnimeGameData` has no builder, but it deserializes its whole database
    /// from JSON, which is enough to reproduce the real-world shapes the export
    /// gets wrong.
    #[derive(Default)]
    struct TestGameData {
        affix_map: &'static str,
        artifact_map: &'static str,
        character_map: &'static str,
        material_map: &'static str,
        property_map: &'static str,
        skill_element_map: &'static str,
        skill_type_map: &'static str,
        weapon_map: &'static str,
        /// `(female, male)`; `None` is the 7.1 dump, where both are `null`.
        tps_avatar_ids: Option<(u32, u32)>,
        /// The `spincrystals` map's inside (music id → item id).
        spincrystals: &'static str,
        /// The `recipes` map's inside (recipe id → most proficiency).
        recipes: &'static str,
        /// The `crafting` object's inside (`"combine": [...]`, ...).
        crafting: &'static str,
        /// The `id_tables` object's inside (`"npcs_met": [...]`, ...).
        id_tables: &'static str,
        /// The `exploration` object's inside; empty leaves it out.
        exploration: &'static str,
        /// The `endgame` object's inside; empty leaves it out.
        endgame: &'static str,
        /// The `chests` map's inside (gadget id → tier); empty leaves it out.
        chests: &'static str,
        /// The `objects` map's inside (gadget id → kind); empty leaves it out.
        objects: &'static str,
        /// The item hint reason of a chest's opening; `None` leaves it out.
        chest_credit_reason: Option<u32>,
    }

    impl TestGameData {
        fn build(&self) -> AnimeGameData {
            let (tps_female, tps_male) = match self.tps_avatar_ids {
                Some((female, male)) => (female.to_string(), male.to_string()),
                None => ("null".to_string(), "null".to_string()),
            };
            let json = format!(
                r#"{{
                    "version": 4,
                    "git_hash": "test",
                    "affix_map": {{{}}},
                    "artifact_map": {{{}}},
                    "character_map": {{{}}},
                    "material_map": {{{}}},
                    "property_map": {{{}}},
                    "set_map": {{}},
                    "skill_element_map": {{{}}},
                    "skill_type_map": {{{}}},
                    "tps_avatar_id_female": {tps_female},
                    "tps_avatar_id_male": {tps_male},
                    "weapon_map": {{{}}},
                    "spincrystals": {{{}}},
                    "recipes": {{{}}},
                    "crafting": {{{}}},
                    "id_tables": {{{}}}{}{}{}{}{}
                }}"#,
                self.affix_map,
                self.artifact_map,
                self.character_map,
                self.material_map,
                self.property_map,
                self.skill_element_map,
                self.skill_type_map,
                self.weapon_map,
                self.spincrystals,
                self.recipes,
                self.crafting,
                self.id_tables,
                if self.exploration.is_empty() {
                    String::new()
                } else {
                    format!(r#", "exploration": {{{}}}"#, self.exploration)
                },
                if self.endgame.is_empty() {
                    String::new()
                } else {
                    format!(r#", "endgame": {{{}}}"#, self.endgame)
                },
                if self.chests.is_empty() {
                    String::new()
                } else {
                    format!(r#", "chests": {{{}}}"#, self.chests)
                },
                if self.objects.is_empty() {
                    String::new()
                } else {
                    format!(r#", "objects": {{{}}}"#, self.objects)
                },
                match self.chest_credit_reason {
                    Some(reason) => format!(r#", "chest_credit_reason": {reason}"#),
                    None => String::new(),
                },
            );
            AnimeGameData::new_from_reader(json.as_bytes()).unwrap()
        }
    }

    /// A `PlayerData` over a hand-built game-data database: a skill id the
    /// database does not index and two item ids that share one display name
    /// are the two shapes the export report used to get wrong.
    fn player_data_with(
        character_map: &'static str,
        material_map: &'static str,
        skill_type_map: &'static str,
    ) -> PlayerData {
        PlayerData::new(
            TestGameData {
                character_map,
                material_map,
                skill_type_map,
                ..Default::default()
            }
            .build(),
        )
    }

    /// Export settings that filter nothing out: the tracker's.
    fn settings() -> ExportSettings {
        ExportSettings::for_tracker()
    }

    /// Every artifact roll affix (groups 101 to 501, all tiers of every
    /// stat) as a `TestGameData::affix_map`: the rows of the pinned
    /// `game-data/ExcelBinOutput/ReliquaryAffixExcelConfigData.json.gz`
    /// (public game data) as `fetch_affix_map` stores them. With fewer tiers
    /// of a stat every roll of it would rank tier 1 and `gi_rolls` would lie.
    fn roll_affixes() -> &'static str {
        include_str!("../tests/fixtures/reliquary-roll-affixes.json")
            .trim()
            .strip_prefix('{')
            .and_then(|inside| inside.strip_suffix('}'))
            .unwrap()
    }

    fn character(avatar_id: u32, skill_levels: &[(u32, u32)]) -> AvatarInfo {
        let mut avatar = avatar(avatar_id, &[]);
        for (prop_id, val) in [(4001u32, 90i64), (1002, 6)] {
            let mut prop = teyvatme_protocol::r#gen::protos::PropValue::new();
            prop.val = val;
            avatar.prop_map.insert(prop_id, prop);
        }
        for (skill_id, level) in skill_levels {
            avatar.skill_level_map.insert(*skill_id, *level);
        }
        avatar
    }

    /// A relogin replaces the data, and its bag arrives a message before its
    /// character list: in between (for good, when that connection drops or a
    /// recording ends there) the held data is not an account, and nothing
    /// may be exported from it as one.
    #[test]
    fn a_new_logins_bag_without_its_characters_is_not_an_account() {
        let mut data = player_data();
        assert!(!data.holds_account());
        assert_eq!(data.missing_for(&settings()), Some("characters"));

        data.process_items(&[material_item(104001, 1, 3)]);
        data.process_characters(&[character(10000002, &[])]);
        assert!(data.holds_account());

        // The next login: its bag first.
        data.reset();
        data.process_items(&[material_item(104001, 1, 4)]);
        assert!(!data.holds_account());
        assert_eq!(data.missing_for(&settings()), Some("characters"));
        // The export refuses it rather than writing an empty roster.
        assert!(
            data.export_genshin_optimizer_with_report(&settings())
                .is_err()
        );
        // An export that leaves characters out needs only the bag.
        let gear_only = ExportSettings {
            include_characters: false,
            ..settings()
        };
        assert_eq!(data.missing_for(&gear_only), None);

        // A trial or mirror copy alone is not the roster.
        let mut trial = character(10000002, &[]);
        trial.avatar_type = 2;
        data.process_characters(&[trial]);
        assert!(!data.holds_account());

        data.process_characters(&[character(10000002, &[])]);
        assert!(data.holds_account());

        // Characters without the bag are not an account either.
        data.reset();
        data.process_characters(&[character(10000002, &[])]);
        assert_eq!(data.missing_for(&settings()), Some("inventory"));
    }

    #[test]
    fn artifact_level_zero_is_rejected_rather_than_underflowing() {
        assert_eq!(artifact_export_level(0), None);
        assert_eq!(artifact_export_level(1), Some(0));
        assert_eq!(artifact_export_level(21), Some(20));
    }

    #[test]
    fn material_counts_saturate_instead_of_wrapping() {
        assert_eq!(clamp_material_count(0), 0);
        assert_eq!(clamp_material_count(1_234), 1_234);
        assert_eq!(clamp_material_count(u64::from(u32::MAX)), u32::MAX);
        // Mora caps at 9,999,999,999 in game, which does not fit in a u32.
        assert_eq!(clamp_material_count(9_999_999_999), u32::MAX);
    }

    /// A `PropValue` carrying its number in `val`, field 4.
    fn prop_val(val: i64) -> PropValue {
        let mut prop = PropValue::new();
        prop.val = val;
        prop
    }

    /// A `PropValue` carrying its number in the `ival` oneof, field 2 — the
    /// encoding that used to read as 0 and get the character dropped.
    fn prop_ival(val: i64) -> PropValue {
        let mut prop = PropValue::new();
        prop.value = Some(teyvatme_protocol::r#gen::protos::prop_value::Value::Ival(
            val,
        ));
        prop
    }

    #[test]
    fn avatar_props_reject_negatives_and_out_of_range_values() {
        assert_eq!(
            validated_avatar_prop(&prop_val(90), CHARACTER_LEVEL_RANGE),
            Some(90)
        );
        assert_eq!(
            validated_avatar_prop(&prop_val(1), CHARACTER_LEVEL_RANGE),
            Some(1)
        );
        assert_eq!(
            validated_avatar_prop(&prop_val(0), CHARACTER_LEVEL_RANGE),
            None
        );
        // Above the game's cap but plausible: must be exported, not dropped.
        // Levels 95 and 100 are real, and pinning this check to the old cap of
        // 90 silently threw those characters away.
        assert_eq!(
            validated_avatar_prop(&prop_val(95), CHARACTER_LEVEL_RANGE),
            Some(95)
        );
        assert_eq!(
            validated_avatar_prop(&prop_val(100), CHARACTER_LEVEL_RANGE),
            Some(100)
        );
        assert_eq!(
            validated_avatar_prop(&prop_val(1_001), CHARACTER_LEVEL_RANGE),
            None
        );
        // `as u32` used to turn this into 4294967295, which passes any minimum.
        assert_eq!(
            validated_avatar_prop(&prop_val(-1), CHARACTER_LEVEL_RANGE),
            None
        );
        assert_eq!(
            validated_avatar_prop(&prop_val(0), CHARACTER_ASCENSION_RANGE),
            Some(0)
        );
        assert_eq!(
            validated_avatar_prop(&prop_val(6), CHARACTER_ASCENSION_RANGE),
            Some(6)
        );
        assert_eq!(
            validated_avatar_prop(&prop_val(7), CHARACTER_ASCENSION_RANGE),
            Some(7)
        );
    }

    #[test]
    fn avatar_props_are_read_from_the_ival_oneof_too() {
        // The reported bug: eight characters dropped as `character_invalid_level`
        // because their level arrived in field 2 rather than field 4, decoded as
        // 0, and fell outside 1..=90. Reading only `val` is what did it.
        assert_eq!(
            validated_avatar_prop(&prop_ival(80), CHARACTER_LEVEL_RANGE),
            Some(80)
        );
        assert_eq!(
            validated_avatar_prop(&prop_ival(6), CHARACTER_ASCENSION_RANGE),
            Some(6)
        );
        // Still range checked, whichever field carried it.
        assert_eq!(
            validated_avatar_prop(&prop_ival(0), CHARACTER_LEVEL_RANGE),
            None
        );
        assert_eq!(
            validated_avatar_prop(&prop_ival(-1), CHARACTER_LEVEL_RANGE),
            None
        );
    }

    #[test]
    fn stacks_of_the_same_item_are_summed_not_overwritten() {
        let mut totals = HashMap::new();
        let key = "ChilledMeat".to_string();
        assert_eq!(
            merge_material(&mut totals, key.clone(), 100094, 3),
            MaterialMerge::Merged
        );
        // The same item id under a second guid: a real total, not a collision.
        assert_eq!(
            merge_material(&mut totals, key.clone(), 100094, 4),
            MaterialMerge::Merged
        );
        assert_eq!(totals[&key].count, 7);
    }

    #[test]
    fn two_item_ids_sharing_a_good_key_are_reported_as_a_collision() {
        let mut totals = HashMap::new();
        let key = "ChilledMeat".to_string();
        assert_eq!(
            merge_material(&mut totals, key.clone(), 100094, 3),
            MaterialMerge::Merged
        );
        // 100705 is the identically named quest prop. Summing is deterministic
        // but over-counts the real stack, so the caller has to hear about it.
        assert_eq!(
            merge_material(&mut totals, key.clone(), 100705, 1),
            MaterialMerge::MergedColliding {
                first_item_id: 100094
            }
        );
        assert_eq!(totals[&key].count, 4);
    }

    #[test]
    fn materials_without_a_good_key_are_dropped() {
        let mut totals = HashMap::new();
        // The 16 items named "？？？" all transform to the empty key.
        let key = good::to_good_key("？？？");
        assert!(key.is_empty());
        assert_eq!(
            merge_material(&mut totals, key, 100001, 5),
            MaterialMerge::NoKey
        );
        assert!(totals.is_empty());
    }

    #[test]
    fn material_totals_saturate() {
        let mut totals = HashMap::new();
        let key = "Mora".to_string();
        merge_material(&mut totals, key.clone(), 202, u32::MAX);
        merge_material(&mut totals, key.clone(), 202, 10);
        assert_eq!(totals[&key].count, u32::MAX);
    }

    #[test]
    fn virtual_items_sharing_guid_zero_do_not_overwrite_each_other() {
        let mut data = player_data();
        data.process_items(&[
            material_item(106, 0, 160),   // Original Resin
            material_item(201, 0, 1_234), // Primogem
            material_item(203, 0, 5),     // Genesis Crystal
            material_item(204, 0, 2_400), // Realm Currency
        ]);

        assert_eq!(data.items.len(), 4);
        assert_eq!(data.items[&(106, 0)].material().count, 160);
        assert_eq!(data.items[&(204, 0)].material().count, 2_400);
    }

    #[test]
    fn mora_and_the_quest_adventurers_experience_are_still_skipped() {
        let mut data = player_data();
        data.process_items(&[material_item(202, 0, 1_000), material_item(120292, 0, 1)]);
        assert!(data.items.is_empty());
    }

    #[test]
    fn equipment_moved_between_characters_is_reattributed() {
        let mut data = player_data();
        data.process_characters(&[avatar(10000021, &[1, 2]), avatar(10000022, &[3])]);
        assert_eq!(data.character_equip_guid_map.get(&2), Some(&10000021));

        // Artifact 2 is moved to 10000022 and both avatars are re-sent.
        data.process_characters(&[avatar(10000021, &[1]), avatar(10000022, &[3, 2])]);
        assert_eq!(data.character_equip_guid_map.get(&1), Some(&10000021));
        assert_eq!(data.character_equip_guid_map.get(&2), Some(&10000022));

        // Unequipping is reflected too, as long as the holder is in the packet.
        data.process_characters(&[avatar(10000022, &[3])]);
        assert_eq!(data.character_equip_guid_map.get(&2), None);
        // ... and an avatar the packet never mentions keeps its equipment.
        assert_eq!(data.character_equip_guid_map.get(&1), Some(&10000021));
    }

    #[test]
    fn a_trial_copy_leaves_the_owned_characters_gear_alone() {
        // The Imaginarium Theater's copy of an owned character (7.1: a
        // lineup reply, AvatarAddNotify) arrives alone. It used to clear the
        // owned avatar's equip map before being skipped, so the export lost
        // that character's weapon and artifacts for the rest of the session.
        let trial = |avatar_id, equips: &[u64]| {
            let mut copy = avatar(avatar_id, equips);
            copy.avatar_type = 3;
            copy
        };
        let mut data = player_data();
        data.process_characters(&[avatar(10000021, &[1, 2]), avatar(10000022, &[3])]);
        data.process_characters(&[trial(10000021, &[]), trial(10000022, &[90])]);
        assert_eq!(data.character_equip_guid_map.get(&1), Some(&10000021));
        assert_eq!(data.character_equip_guid_map.get(&2), Some(&10000021));
        assert_eq!(data.character_equip_guid_map.get(&3), Some(&10000022));
        assert_eq!(data.character_equip_guid_map.get(&90), None);
        assert_eq!(data.characters[&10000021].avatar_type, 1);

        // A copy listed before its owned avatar in one roster maps nothing.
        let mut data = player_data();
        data.process_characters(&[trial(10000021, &[90]), avatar(10000021, &[1])]);
        assert_eq!(data.character_equip_guid_map.get(&90), None);
        assert_eq!(data.character_equip_guid_map.get(&1), Some(&10000021));
    }

    #[test]
    fn only_known_currency_properties_reach_the_export() {
        let mut data = player_data();
        data.process_properties(&HashMap::from([
            (10016, 9_999_999_999), // Mora, larger than u32::MAX
            (10020, 160),           // Original Resin
            (10013, 60),            // Adventure Rank: real, but not a material
            (811111111, 145353067), // garbage id from a false positive match
        ]));

        let mut report = ExportReport::default();
        let materials = data.export_genshin_optimizer_materials(&mut report);

        assert_eq!(materials.get("Mora"), Some(&u32::MAX));
        assert_eq!(materials.get("OriginalResin"), Some(&160));
        assert_eq!(materials.len(), 2);
        assert!(!materials.keys().any(|key| key.starts_with("Property")));
        assert_eq!(report.summary(), "saturated_currency: 1");
    }

    #[test]
    fn unknown_materials_are_counted_rather_than_vanishing() {
        let mut data = player_data();
        data.process_items(&[material_item(104003, 7, 12)]);

        let mut report = ExportReport::default();
        let materials = data.export_genshin_optimizer_materials(&mut report);

        assert!(materials.is_empty());
        assert_eq!(report.summary(), "unknown_material: 1");
    }

    #[test]
    fn export_report_summary_is_deterministic() {
        let mut report = ExportReport::default();
        assert!(report.is_empty());
        report.record_dropped("unknown_material");
        report.record_dropped("unknown_artifact");
        report.record_dropped("unknown_material");
        assert!(!report.is_empty());
        assert_eq!(report.summary(), "unknown_artifact: 1, unknown_material: 2");
    }

    #[test]
    fn degraded_fields_never_make_the_report_look_like_a_dropped_entity() {
        let mut report = ExportReport::default();
        report.record_degraded("unknown_skill");
        report.record_degraded("unknown_skill");
        report.record_degraded("unknown_equip_location");

        // `is_empty` and `summary` drive the UI's error toast, so a degraded
        // field must leave both untouched.
        assert!(report.is_empty());
        assert_eq!(report.summary(), "");
        assert!(report.has_degradations());
        assert_eq!(
            report.degraded_summary(),
            "unknown_equip_location: 1, unknown_skill: 2"
        );
    }

    #[test]
    fn an_unindexed_alternate_sprint_skill_does_not_report_a_dropped_entity() {
        // Kamisato Ayaka's depot is `skills: [10024, 10018, 10013, 0]` with
        // `energySkill: 10019`; `teyvatme-game-data` only indexes slots 0 and 1
        // plus the energy skill, so 10013 is missing from `skill_type_map` for
        // every build. Recording that as a dropped entity put a permanent red
        // "Export incomplete" toast in front of every Ayaka and Mona owner.
        let mut data = player_data_with(
            r#""10000002": "Kamisato Ayaka""#,
            "",
            r#""10024": "Auto", "10018": "Skill", "10019": "Burst""#,
        );
        data.process_characters(&[character(
            10000002,
            &[(10024, 9), (10018, 10), (10013, 1), (10019, 8)],
        )]);

        let mut report = ExportReport::default();
        let characters = data.export_genshin_optimizer_characters(&settings(), &mut report);

        // The character is exported in full; only the sprint level is ignored.
        assert_eq!(characters.len(), 1);
        assert_eq!(characters[0].key, "KamisatoAyaka");
        assert_eq!(characters[0].talent.auto, 9);
        assert_eq!(characters[0].talent.skill, 10);
        assert_eq!(characters[0].talent.burst, 8);

        assert!(report.is_empty(), "would toast: {}", report.summary());
        assert_eq!(report.degraded_summary(), "unknown_skill: 1");
    }

    #[test]
    fn an_owned_character_beats_its_mirror_copy_in_either_order() {
        // 7.1 lists Varka, Vesna and the Traveler twice: the owned avatar
        // (type 1) and a mirror copy (type 3) under the same avatar id. The
        // mirror arriving last used to replace the owned one and drop the
        // character from the export.
        let mirror = |avatar_id| {
            let mut copy = character(avatar_id, &[]);
            copy.avatar_type = 3;
            copy.prop_map.get_mut(&4001).unwrap().val = 1;
            copy
        };
        for roster in [
            vec![character(10000128, &[]), mirror(10000128)],
            vec![mirror(10000128), character(10000128, &[])],
        ] {
            let mut data = player_data_with(r#""10000128": "Varka""#, "", "");
            data.process_characters(&roster);
            let mut report = ExportReport::default();
            let characters = data.export_genshin_optimizer_characters(&settings(), &mut report);
            assert_eq!(characters.len(), 1);
            assert_eq!(characters[0].key, "Varka");
            assert_eq!(
                characters[0].level, 90,
                "the owned avatar's level, not the copy's"
            );
        }

        // A mirror on its own is still not an owned character.
        let mut data = player_data_with(r#""10000128": "Varka""#, "", "");
        data.process_characters(&[mirror(10000128)]);
        let mut report = ExportReport::default();
        assert!(
            data.export_genshin_optimizer_characters(&settings(), &mut report)
                .is_empty()
        );
    }

    #[test]
    fn tps_placeholders_are_left_out_when_the_game_data_lacks_their_ids() {
        // The 7.1 dump: both const lookups fail, and both placeholders are in
        // the avatar table as "Traveler".
        let mut data = player_data_with(
            r#""10000046": "Hu Tao", "10000134": "Traveler", "10000135": "Traveler""#,
            "",
            "",
        );
        data.process_characters(&[
            character(10000046, &[]),
            character(10000134, &[]),
            character(10000135, &[]),
        ]);

        let mut report = ExportReport::default();
        let characters = data.export_genshin_optimizer_characters(&settings(), &mut report);

        let keys: Vec<&str> = characters.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["HuTao"]);
        assert!(report.is_empty(), "{}", report.summary());
    }

    #[test]
    fn held_character_count_excludes_mirrors_trials_and_tps_placeholders() {
        let mut data = player_data_with(r#""10000046": "Hu Tao", "10000005": "Traveler""#, "", "");
        let non_formal = |avatar_id, avatar_type| {
            let mut copy = character(avatar_id, &[]);
            copy.avatar_type = avatar_type;
            copy
        };
        data.process_characters(&[
            character(10000046, &[]),
            character(10000005, &[]),
            character(TPS_AVATAR_ID_MALE, &[]),
            character(TPS_AVATAR_ID_FEMALE, &[]),
            non_formal(10000060, 3),
            non_formal(10000030, 3),
            non_formal(10000075, 2),
            non_formal(10000015, 0),
        ]);

        assert_eq!(data.characters.len(), 8);
        assert_eq!(data.held_counts().characters, 2);
        let mut report = ExportReport::default();
        assert_eq!(
            data.export_genshin_optimizer_characters(&settings(), &mut report)
                .len(),
            2
        );
    }

    #[test]
    fn held_character_count_uses_game_data_placeholder_ids() {
        let mut data = PlayerData::new(
            TestGameData {
                tps_avatar_ids: Some((10000999, 10000998)),
                ..Default::default()
            }
            .build(),
        );
        data.process_characters(&[
            avatar(10000005, &[]),
            avatar(10000999, &[]),
            avatar(10000998, &[]),
        ]);

        // Counting owned avatars does not require a known export key or level.
        assert_eq!(data.held_counts().characters, 1);
    }

    #[test]
    fn tps_avatar_ids_come_from_the_game_data_when_it_has_them() {
        let with_ids = TestGameData {
            tps_avatar_ids: Some((10000999, 10000998)),
            ..Default::default()
        };
        assert_eq!(tps_avatar_ids(&with_ids.build()), [10000999, 10000998]);

        let without = TestGameData::default();
        assert_eq!(
            tps_avatar_ids(&without.build()),
            [TPS_AVATAR_ID_FEMALE, TPS_AVATAR_ID_MALE]
        );
        assert_eq!(tps_avatar_ids(&AnimeGameData::new()), [10000135, 10000134]);
    }

    #[test]
    fn colliding_item_ids_are_summed_but_reported_without_toasting() {
        // 101003 is the Crystal Chunk you mine; 339011 is an identically named
        // quest prop. Both are real ids in the baked game data.
        let mut data = player_data_with(
            "",
            r#""101003": "Crystal Chunk", "339011": "Crystal Chunk""#,
            "",
        );
        data.process_items(&[material_item(101003, 11, 500), material_item(339011, 12, 1)]);

        let mut report = ExportReport::default();
        let materials = data.export_genshin_optimizer_materials(&mut report);

        assert_eq!(materials.get("CrystalChunk"), Some(&501));
        // Nothing was dropped, so no error toast -- but the inflation is
        // visible instead of silent.
        assert!(report.is_empty(), "would toast: {}", report.summary());
        assert_eq!(report.degraded_summary(), "merged_material_ids: 1");
    }

    #[test]
    fn zero_count_virtual_items_do_not_reach_the_export() {
        // Re-keying `items` by `(item_id, guid)` stopped the guid-0 virtual
        // items colliding, which un-hid Character EXP (101), Adventure EXP
        // (102), Companionship EXP (105) and Story Key (107). All four are in
        // the tracker's material catalog, so an empty one would mint a
        // permanent dictionary row and a 0 line on the Materials page.
        let mut data = player_data_with("", r#""101": "Character EXP", "107": "Story Key""#, "");
        data.process_items(&[material_item(101, 0, 0), material_item(107, 0, 3)]);

        let mut report = ExportReport::default();
        let materials = data.export_genshin_optimizer_materials(&mut report);

        assert_eq!(materials.get("CharacterEXP"), None);
        // A real holding still exports.
        assert_eq!(materials.get("StoryKey"), Some(&3));
        assert!(report.is_empty());
        assert!(!report.has_degradations());
    }

    #[test]
    fn reset_clears_captured_state() {
        let mut data = player_data();
        data.process_items(&[material_item(104003, 7, 12)]);
        data.process_characters(&[avatar(10000021, &[7])]);
        data.process_properties(&HashMap::from([(10016, 5)]));

        data.reset();

        assert!(data.items.is_empty());
        assert!(data.characters.is_empty());
        assert!(data.properties.is_empty());
        assert!(data.achievements.is_empty());
        assert!(data.character_equip_guid_map.is_empty());
    }

    #[test]
    fn destroyed_items_stop_being_exported() {
        let mut data = player_data();
        data.process_items(&[
            material_item(104003, 7, 12),
            material_item(104003, 8, 3),
            material_item(104004, 9, 1),
        ]);

        assert_eq!(data.remove_items(&[8, 9]), 2);

        assert_eq!(data.items.len(), 1);
        assert!(data.items.contains_key(&(104003, 7)));
    }

    #[test]
    fn a_delete_list_the_inventory_does_not_hold_changes_nothing() {
        // The delete matcher reports candidates, and the shape it keys on is
        // shared with avatar-team packets whose guids are drawn from the same
        // counter. Reporting 0 is what tells the caller not to stamp an
        // inventory-changed timestamp.
        let mut data = player_data();
        data.process_items(&[material_item(104003, 7, 12)]);

        assert_eq!(data.remove_items(&[8, 9, 10]), 0);
        assert_eq!(data.items.len(), 1);
    }

    #[test]
    fn destroying_gear_clears_its_character_attribution() {
        let mut data = player_data();
        data.process_items(&[material_item(104003, 7, 1)]);
        data.process_characters(&[avatar(10000021, &[7])]);
        assert_eq!(data.character_equip_guid_map.get(&7), Some(&10000021));

        data.remove_items(&[7]);

        assert!(data.character_equip_guid_map.is_empty());
    }

    #[test]
    fn guid_zero_is_never_honoured_in_a_delete_list() {
        // Every virtual item (Primogems, resin) carries guid 0, so honouring it
        // would wipe the lot in one packet.
        let mut data = player_data();
        data.process_items(&[material_item(201, 0, 1600), material_item(106, 0, 80)]);

        assert_eq!(data.remove_items(&[0]), 0);
        assert_eq!(data.items.len(), 2);
    }

    // -- gi_player ---------------------------------------------------------------

    /// The property values of a real 7.1 login notify that `gi_player` and the
    /// currency export read, as captured on 2026-10-04 (currencies changed).
    fn login_properties() -> HashMap<u32, u64> {
        HashMap::from([
            (10010, 24_000),        // max stamina
            (10011, 22_320),        // current stamina: not reported
            (10013, 60),            // Adventure Rank
            (10014, 0),             // AR EXP
            (10015, 1_600),         // Primogems
            (10016, 12_345_678),    // Mora
            (10019, 8),             // World Level
            (10020, 124),           // Original Resin
            (10025, 0),             // Genesis Crystals
            (10027, 3),             // Story Keys
            (10039, 9),             // World Level limit
            (10040, 1_790_953_954), // WL adjust cooldown: not reported
            (10042, 2_400),         // Realm Currency
        ])
    }

    /// `(uid << 32) + counter`, the way the game mints guids.
    fn minted_guid(uid: u64, counter: u64) -> u64 {
        (uid << 32) | counter
    }

    #[test]
    fn gi_player_reads_the_login_property_snapshot() {
        let mut data = player_data().with_game_data_sha(Some("792978e5"));
        data.process_properties(&login_properties());
        data.process_items(&[material_item(104003, minted_guid(811_111_111, 7), 12)]);

        assert_eq!(
            data.gi_player(),
            Some(good::GiPlayer {
                uid: Some(811_111_111),
                ar: Some(60),
                ar_exp: Some(0),
                wl: Some(8),
                wl_limit: Some(9),
                resin: Some(124),
                story_keys: Some(3),
                max_stamina: Some(24_000),
                game_data: Some("792978e5".to_string()),
                nickname: None,
                signature: None,
                name_card: None,
                profile_picture: None,
                birthday: None,
            })
        );
    }

    #[test]
    fn the_currency_export_is_unchanged_by_gi_player() {
        let mut data = player_data();
        data.process_properties(&login_properties());

        let mut report = ExportReport::default();
        let materials = data.export_genshin_optimizer_materials(&mut report);

        assert_eq!(
            materials,
            HashMap::from([
                ("Primogem".to_string(), 1_600),
                ("Mora".to_string(), 12_345_678),
                ("OriginalResin".to_string(), 124),
                ("GenesisCrystal".to_string(), 0),
                ("RealmCurrency".to_string(), 2_400),
            ])
        );
        assert!(report.is_empty());
    }

    #[test]
    fn implausible_player_values_are_left_out() {
        let mut data = player_data();
        data.process_properties(&HashMap::from([
            (10013, 61),            // AR above the tracker's 60
            (10019, 10),            // WL above 9
            (10039, 9),             // fine
            (10020, 2_001),         // resin above the refill cap
            (10027, 3),             // fine
            (10010, 0),             // no stamina bar is empty
            (10014, 1_790_953_954), // a timestamp where EXP should be
        ]));

        let (player, mut rejected) = data.checked_gi_player();
        assert_eq!(
            player,
            Some(good::GiPlayer {
                wl_limit: Some(9),
                story_keys: Some(3),
                ..Default::default()
            })
        );
        rejected.sort_unstable();
        assert_eq!(
            rejected,
            [
                (10010, 0),
                (10013, 61),
                (10014, 1_790_953_954),
                (10019, 10),
                (10020, 2_001),
            ]
        );
    }

    #[test]
    fn the_range_edges_are_plausible() {
        let mut data = player_data();
        data.process_properties(&HashMap::from([(10013, 1), (10019, 0), (10020, 2_000)]));
        let player = data.gi_player().expect("values were captured");
        assert_eq!(player.ar, Some(1));
        assert_eq!(player.wl, Some(0));
        assert_eq!(player.resin, Some(2_000));
    }

    #[test]
    fn nothing_known_about_the_account_means_no_gi_player() {
        // Not even the game data is reported on its own.
        let data = player_data().with_game_data_sha(Some("792978e5"));
        assert_eq!(data.gi_player(), None);

        // Guids too small to carry a UID, and no properties.
        let mut data = player_data();
        data.process_items(&[material_item(104003, 7, 12)]);
        data.process_characters(&[avatar(10000046, &[])]);
        assert_eq!(data.gi_player(), None);
    }

    #[test]
    fn the_uid_is_the_top_half_nearly_every_item_agrees_on() {
        let mut data = player_data();
        // Virtual items carry guid 0 and say nothing either way.
        data.process_items(&[material_item(201, 0, 1_600)]);
        assert_eq!(data.account_uid(), None);

        let items: Vec<_> = (1..=20)
            .map(|n| material_item(104_000 + n, minted_guid(800_000_001, u64::from(n)), 3))
            .collect();
        data.process_items(&items);
        assert_eq!(data.account_uid(), Some(800_000_001));

        // Character guids can't take it away, even when they disagree.
        let mut hu_tao = avatar(10000046, &[]);
        hu_tao.guid = minted_guid(123_456_789, 2);
        data.process_characters(&[hu_tao]);
        assert_eq!(data.account_uid(), Some(800_000_001));

        // One stray item among 21 doesn't spoil it (95% agree).
        data.process_items(&[material_item(105_000, minted_guid(800_000_002, 1), 1)]);
        assert_eq!(data.account_uid(), Some(800_000_001));
    }

    #[test]
    fn co_op_pickups_dont_cost_the_uid_while_the_characters_back_it() {
        let own = |n: u64| material_item(104_000 + n as u32, minted_guid(800_000_001, n), 3);
        // Picked up in other players' worlds: their top halves.
        let foreign =
            |n: u64| material_item(105_000 + n as u32, minted_guid(800_000_100 + n % 3, n), 1);
        let mut data = player_data();
        data.process_items(&(1..=20).map(own).collect::<Vec<_>>());
        data.process_items(&(1..=5).map(foreign).collect::<Vec<_>>());
        // 20 of 25 (80%) and no character held: not claimed, as before.
        assert_eq!(data.account_uid(), None);

        // The characters are the account's own: with them, 80% is enough.
        let mut hu_tao = avatar(10000046, &[]);
        hu_tao.guid = minted_guid(800_000_001, 500);
        data.process_characters(&[hu_tao]);
        assert_eq!(data.account_uid(), Some(800_000_001));

        // Not when the account's items are no longer more than half...
        data.process_items(&(6..=25).map(foreign).collect::<Vec<_>>());
        assert_eq!(data.account_uid(), None);
    }

    #[test]
    fn characters_of_another_uid_dont_back_the_items() {
        let mut data = player_data();
        let items: Vec<_> = (1..=20)
            .map(|n| material_item(104_000 + n, minted_guid(800_000_001, u64::from(n)), 3))
            .chain(
                (1..=5)
                    .map(|n| material_item(105_000 + n, minted_guid(800_000_002, u64::from(n)), 1)),
            )
            .collect();
        data.process_items(&items);
        let mut hu_tao = avatar(10000046, &[]);
        hu_tao.guid = minted_guid(800_000_002, 500);
        data.process_characters(&[hu_tao]);
        assert_eq!(data.account_uid(), None);
    }

    #[test]
    fn changed_items_are_taken_only_for_the_account() {
        let mut data = player_data();
        // No inventory yet: no UID to check against, nothing taken.
        assert_eq!(
            data.change_items(&[material_item(104_013, minted_guid(800_000_001, 1), 5)]),
            0
        );
        let items: Vec<_> = (1..=20)
            .map(|n| material_item(104_000 + n, minted_guid(800_000_001, u64::from(n)), 3))
            .collect();
        data.process_items(&items);

        // A new count for a held stack, and a new stack.
        let taken = data.change_items(&[
            material_item(104_001, minted_guid(800_000_001, 1), 9),
            material_item(104_100, minted_guid(800_000_001, 99), 2),
        ]);
        assert_eq!(taken, 2);
        let count = |data: &PlayerData, id: u32, guid: u64| {
            data.items
                .get(&(id, guid))
                .map(|item| item.material().count)
        };
        assert_eq!(count(&data, 104_001, minted_guid(800_000_001, 1)), Some(9));
        assert_eq!(count(&data, 104_100, minted_guid(800_000_001, 99)), Some(2));

        // Another account's guid is some other packet: nothing changes.
        assert_eq!(
            data.change_items(&[material_item(104_001, minted_guid(800_000_002, 1), 1)]),
            0
        );
        assert_eq!(count(&data, 104_001, minted_guid(800_000_001, 1)), Some(9));

        // A stack down to 0 is gone.
        assert_eq!(
            data.change_items(&[material_item(104_002, minted_guid(800_000_001, 2), 0)]),
            1
        );
        assert_eq!(count(&data, 104_002, minted_guid(800_000_001, 2)), None);
    }

    #[test]
    fn the_logins_uid_wins_over_the_guids_vote() {
        let mut data = player_data();
        // Before any item or character: the login's UID is already known.
        data.set_login_uid(Some(812_345_678));
        assert_eq!(data.account_uid(), Some(812_345_678));
        assert_eq!(data.gi_player().and_then(|p| p.uid), Some(812_345_678));
        let check = data.uid_check();
        assert_eq!(check.uid, Some(812_345_678));
        assert_eq!(check.source.as_deref(), Some("login"));

        // The guids agreeing changes nothing, and warns of nothing.
        let own: Vec<_> = (1..=20)
            .map(|n| material_item(104_000 + n, minted_guid(812_345_678, u64::from(n)), 3))
            .collect();
        data.process_items(&own);
        assert_eq!(data.account_uid(), Some(812_345_678));
        assert_eq!(data.uid_warnings.get(), 0);

        // Reset: the login's UID goes with the login, the vote answers.
        data.reset();
        assert_eq!(data.login_uid(), None);
        assert_eq!(data.account_uid(), None);
        data.process_items(&own);
        assert_eq!(data.account_uid(), Some(812_345_678));
        assert_eq!(data.uid_check().source.as_deref(), Some("items"));
        assert_eq!(data.uid_check().uid, Some(812_345_678));
    }

    #[test]
    fn a_disagreement_is_warned_of_once_and_the_login_is_believed() {
        let mut data = player_data();
        data.process_items(
            &(1..=20)
                .map(|n| material_item(104_000 + n, minted_guid(800_000_001, u64::from(n)), 3))
                .collect::<Vec<_>>(),
        );
        data.set_login_uid(Some(812_345_678));
        for _ in 0..5 {
            assert_eq!(data.account_uid(), Some(812_345_678));
        }
        let (good, _) = data.export_at(&ExportSettings::for_tracker(), 1_700_000_000_000);
        assert_eq!(good.gi_player.unwrap().uid, Some(812_345_678));
        assert_eq!(data.uid_warnings.get(), 1, "once per disagreement");
        // Another disagreement is said again.
        data.set_login_uid(Some(812_345_679));
        data.account_uid();
        data.account_uid();
        assert_eq!(data.uid_warnings.get(), 2);
        // The vote itself is unchanged, cache and all.
        assert_eq!(data.guid_uid(), Some(800_000_001));
    }

    #[test]
    fn changed_items_are_checked_against_the_guids_uid_not_the_logins() {
        let mut data = player_data();
        data.process_items(
            &(1..=20)
                .map(|n| material_item(104_000 + n, minted_guid(800_000_001, u64::from(n)), 3))
                .collect::<Vec<_>>(),
        );
        data.set_login_uid(Some(812_345_678));
        // An item of the login's number but not the guids' is not taken...
        assert_eq!(
            data.change_items(&[material_item(104_001, minted_guid(812_345_678, 1), 9)]),
            0
        );
        // ...one of the guids' number is.
        assert_eq!(
            data.change_items(&[material_item(104_001, minted_guid(800_000_001, 1), 9)]),
            1
        );
    }

    #[test]
    fn a_login_uid_names_a_co_op_heavy_account_before_its_characters_come() {
        // The 1.18.3 case: most of the bag picked up in other players'
        // worlds, and the characters not here yet. The vote claims nothing;
        // the login's UID is known all the same.
        let own = |n: u64| material_item(104_000 + n as u32, minted_guid(812_345_678, n), 3);
        let foreign =
            |n: u64| material_item(105_000 + n as u32, minted_guid(800_000_100 + n % 3, n), 1);
        let mut data = player_data();
        data.set_login_uid(Some(812_345_678));
        data.process_items(&(1..=10).map(own).collect::<Vec<_>>());
        data.process_items(&(1..=30).map(foreign).collect::<Vec<_>>());
        assert_eq!(data.guid_uid(), None, "the vote alone claims nothing");
        assert_eq!(data.account_uid(), Some(812_345_678));
        assert!(data.characters.is_empty());
        assert_eq!(
            data.uid_warnings.get(),
            0,
            "no vote, nothing to disagree with"
        );
    }

    #[test]
    fn characters_that_contradict_the_login_uid_win_and_each_answer_is_warned_of() {
        // The bag and every character say 800000001; the login said
        // 812345678 (misread, stale or forged): the characters are direct
        // evidence of whose data this is.
        let mut data = player_data();
        data.set_login_uid(Some(812_345_678));
        data.process_items(
            &(1..=20)
                .map(|n| material_item(104_000 + n, minted_guid(800_000_001, u64::from(n)), 3))
                .collect::<Vec<_>>(),
        );
        // Before the characters the login answers (the vote alone is not
        // enough to overrule it).
        assert_eq!(data.account_uid(), Some(812_345_678));
        assert_eq!(data.uid_check().source.as_deref(), Some("login"));
        assert_eq!(data.uid_warnings.get(), 1);

        let characters: Vec<_> = (0..3u32)
            .map(|n| {
                let mut avatar = character(10_000_002 + n, &[]);
                avatar.guid = minted_guid(800_000_001, 1_000 + u64::from(n));
                avatar
            })
            .collect();
        data.process_characters(&characters);
        for _ in 0..3 {
            assert_eq!(data.account_uid(), Some(800_000_001));
        }
        let check = data.uid_check();
        assert_eq!(check.uid, Some(800_000_001));
        assert_eq!(check.source.as_deref(), Some("items"));
        let (good, _) = data.export_at(&ExportSettings::for_tracker(), 1_700_000_000_000);
        assert_eq!(good.gi_player.unwrap().uid, Some(800_000_001));
        // The same numbers, but another answer within the login: said
        // again, once (login used, then items used: two lines).
        assert_eq!(data.uid_warnings.get(), 2);
    }

    /// `count` characters whose guids carry `uid`.
    fn characters_of(uid: u64, count: u32) -> Vec<AvatarInfo> {
        (0..count)
            .map(|n| {
                let mut avatar = character(10_000_002 + n, &[]);
                avatar.guid = minted_guid(uid, 1_000 + u64::from(n));
                avatar
            })
            .collect()
    }

    #[test]
    fn characters_that_contradict_the_login_with_no_vote_leave_no_uid() {
        // The login said 812345678; the bag is all other players' items
        // (no vote), and every character says 800000001.
        let foreign =
            |n: u64| material_item(105_000 + n as u32, minted_guid(800_000_100 + n % 3, n), 1);
        let mut data = player_data();
        data.set_login_uid(Some(812_345_678));
        data.process_items(&(1..=30).map(foreign).collect::<Vec<_>>());
        assert_eq!(data.guid_uid(), None, "no vote");
        // Two characters are not enough to overrule the login.
        data.process_characters(&characters_of(800_000_001, 2));
        assert_eq!(data.account_uid(), Some(812_345_678));
        assert_eq!(data.uid_warnings.get(), 0);

        data.process_characters(&characters_of(800_000_001, 4));
        for _ in 0..3 {
            assert_eq!(data.account_uid(), None);
        }
        assert_eq!(data.uid_warnings.get(), 1, "one warning");
        let check = data.uid_check();
        assert_eq!(check.uid, None);
        assert_eq!(check.source, None);
        assert!(check.withheld.is_some(), "the check says why");
        let (good, _) = data.export_at(&ExportSettings::for_tracker(), 1_700_000_000_000);
        assert_eq!(good.gi_player.and_then(|player| player.uid), None);
        assert_eq!(data.uid_warnings.get(), 1, "still one");
    }

    #[test]
    fn exactly_the_fewest_characters_contradict_the_login() {
        // CHARACTERS_CONTRADICT_MIN characters, no fewer, are enough.
        let foreign =
            |n: u64| material_item(105_000 + n as u32, minted_guid(800_000_100 + n % 3, n), 1);
        let mut data = player_data();
        data.set_login_uid(Some(812_345_678));
        data.process_items(&(1..=30).map(foreign).collect::<Vec<_>>());
        data.process_characters(&characters_of(800_000_001, 3));
        assert_eq!(data.characters.len(), 3);
        assert_eq!(data.account_uid(), None, "three characters withhold it");
        assert!(data.uid_check().withheld.is_some());
    }

    #[test]
    fn characters_that_contradict_the_login_with_a_backed_vote_give_the_vote() {
        let mut data = player_data();
        data.set_login_uid(Some(812_345_678));
        data.process_items(
            &(1..=20)
                .map(|n| material_item(104_000 + n, minted_guid(800_000_001, u64::from(n)), 3))
                .collect::<Vec<_>>(),
        );
        data.process_characters(&characters_of(800_000_001, 5));
        assert_eq!(data.account_uid(), Some(800_000_001));
        let check = data.uid_check();
        assert_eq!(check.source.as_deref(), Some("items"));
        assert_eq!(check.withheld, None);
        assert_eq!(data.uid_warnings.get(), 1);
    }

    #[test]
    fn characters_agreeing_with_the_login_keep_it_without_a_word() {
        // The 1.18.3 co-op case with its characters: a bag mostly other
        // players' (no vote), every character the login's own.
        let own = |n: u64| material_item(104_000 + n as u32, minted_guid(812_345_678, n), 3);
        let foreign =
            |n: u64| material_item(105_000 + n as u32, minted_guid(800_000_100 + n % 3, n), 1);
        let mut data = player_data();
        data.set_login_uid(Some(812_345_678));
        data.process_items(&(1..=10).map(own).collect::<Vec<_>>());
        data.process_items(&(1..=30).map(foreign).collect::<Vec<_>>());
        data.process_characters(&characters_of(812_345_678, 6));
        assert_eq!(data.account_uid(), Some(812_345_678));
        let check = data.uid_check();
        assert_eq!(check.source.as_deref(), Some("login"));
        assert_eq!(check.withheld, None);
        assert_eq!(data.uid_warnings.get(), 0);
    }

    #[test]
    fn the_login_and_the_characters_agreeing_warn_of_nothing() {
        let mut data = player_data();
        data.set_login_uid(Some(812_345_678));
        data.process_items(
            &(1..=20)
                .map(|n| material_item(104_000 + n, minted_guid(812_345_678, u64::from(n)), 3))
                .collect::<Vec<_>>(),
        );
        let mut avatar = character(10_000_002, &[]);
        avatar.guid = minted_guid(812_345_678, 1_000);
        data.process_characters(&[avatar]);
        assert_eq!(data.account_uid(), Some(812_345_678));
        assert_eq!(data.uid_check().source.as_deref(), Some("login"));
        assert_eq!(data.uid_warnings.get(), 0);
    }

    #[test]
    fn a_hand_over_carries_the_login_uid() {
        let mut data = player_data();
        data.process_items(&[material_item(104001, minted_guid(812_345_678, 1), 3)]);
        data.set_login_uid(Some(812_345_678));
        let handover = data.handover();
        let json = serde_json::to_vec(&handover).unwrap();
        let back: PlayerHandover = serde_json::from_slice(&json).unwrap();
        assert_eq!(back, handover);
        let mut resumed = player_data();
        resumed.resume(back);
        assert_eq!(resumed.login_uid(), Some(812_345_678));

        // A hand-over written by 1.18.4 has no such field: it loads, and the
        // vote answers as it did there.
        let mut json: serde_json::Value = serde_json::to_value(&handover).unwrap();
        json.as_object_mut().unwrap().remove("login_uid");
        let old: PlayerHandover = serde_json::from_value(json).unwrap();
        let mut resumed = player_data();
        resumed.set_login_uid(Some(812_345_679));
        assert_eq!(resumed.resume(old), 0);
        assert_eq!(resumed.login_uid(), None, "not a login UID it held before");
        assert_eq!(resumed.account_uid(), Some(812_345_678));
    }

    #[test]
    fn guids_that_split_claim_no_uid() {
        let mut data = player_data();
        data.process_items(&[
            material_item(104003, minted_guid(800_000_001, 1), 3),
            material_item(104004, minted_guid(800_000_002, 2), 3),
        ]);
        assert_eq!(data.account_uid(), None);
        assert_eq!(data.gi_player(), None);
    }

    #[test]
    fn reset_forgets_the_account_but_not_the_game_data() {
        let mut data = player_data().with_game_data_sha(Some("792978e5"));
        data.process_properties(&login_properties());
        data.reset();
        assert_eq!(data.gi_player(), None);

        data.process_properties(&HashMap::from([(10013, 45)]));
        assert_eq!(
            data.gi_player().and_then(|player| player.game_data),
            Some("792978e5".to_string())
        );
    }

    // -- the GOOD part stays byte-identical ----------------------------------------

    const GOLDEN_UID: u64 = 800_123_456;
    const GOLDEN_TIMESTAMP_MS: u64 = 1_756_000_000_000;

    /// One of everything GOOD carries -- a character, an artifact and a weapon
    /// on them, one material, one achievement -- and, with `extras`, everything
    /// Teyvat.me adds beside GOOD. The two differ in nothing GOOD can see.
    fn golden_player_data(extras: bool) -> PlayerData {
        let game_data = TestGameData {
            affix_map: roll_affixes(),
            artifact_map: r#""81524": {"set": "Crimson Witch of Flames", "slot": "Flower", "rarity": 5}"#,
            character_map: r#""10000046": "Hu Tao""#,
            material_map: r#""104003": "Hero's Wit""#,
            property_map: r#""10001": "Hp""#,
            skill_type_map: r#""10461": "Auto", "10462": "Skill", "10465": "Burst""#,
            weapon_map: r#""13501": {"name": "Staff of Homa", "rarity": 5}"#,
            ..Default::default()
        };
        let mut data = PlayerData::new(game_data.build())
            .with_game_data_sha(Some("792978e5503ecfba73dcb3562ed44a0d35a2abe2"));

        // Guids only carry a UID with the extras; GOOD never shows a guid.
        let guid = |counter: u64| {
            if extras {
                minted_guid(GOLDEN_UID, counter)
            } else {
                counter
            }
        };

        let mut weapon = Item::new();
        weapon.item_id = 13501;
        weapon.guid = guid(1);
        let mut equip = teyvatme_protocol::r#gen::protos::Equip::new();
        equip.is_locked = true;
        let mut homa = teyvatme_protocol::r#gen::protos::Weapon::new();
        homa.level = 90;
        homa.promote_level = 6;
        homa.affix_map.insert(113501, 0);
        equip.set_weapon(homa);
        weapon.set_equip(equip);

        let mut artifact = Item::new();
        artifact.item_id = 81524;
        artifact.guid = guid(2);
        let mut equip = teyvatme_protocol::r#gen::protos::Equip::new();
        equip.is_locked = true;
        let mut reliquary = teyvatme_protocol::r#gen::protos::Reliquary::new();
        reliquary.level = 21;
        reliquary.main_prop_id = 10001;
        // Crit Rate 3.89, Crit DMG 7.77, Crit Rate 3.89: each its stat's
        // highest roll (`gi_rolls` "041404").
        reliquary.append_prop_id_list = vec![501204, 501224, 501204];
        equip.set_reliquary(reliquary);
        artifact.set_equip(equip);

        data.process_items(&[weapon, artifact, material_item(104003, guid(3), 12)]);

        let mut hu_tao = character(10000046, &[(10461, 10), (10462, 9), (10465, 8)]);
        hu_tao.guid = guid(4);
        hu_tao.equip_guid_list = vec![guid(1), guid(2)];
        if extras {
            hu_tao.fetter_info.mut_or_insert_default().exp_level = 10;
            hu_tao.born_time = 1_646_092_800; // 2022-03-01
        }
        data.process_characters(&[hu_tao]);

        data.process_achievements(&[Achievement {
            id: 80014,
            status: 3,
            finish_timestamp: extras.then_some(1_650_000_000),
            progress: None,
        }]);

        if extras {
            // Everything but the currencies, which GOOD exports as materials.
            data.process_properties(&HashMap::from([
                (10010, 24_000),
                (10013, 60),
                (10014, 0),
                (10019, 8),
                (10027, 3),
                (10039, 9),
            ]));
            data.process_anecdotes(&AnecdoteData {
                anecdotes: vec![
                    teyvatme_protocol::Anecdote {
                        id: 100_001,
                        state: 3,
                        finish_count: 1,
                    },
                    teyvatme_protocol::Anecdote {
                        id: 101_604,
                        state: 0,
                        finish_count: 3,
                    },
                ],
                unlocked_areas: vec![1, 2],
                reward: Some(teyvatme_protocol::AnecdoteReward {
                    index: 0,
                    progress: 1,
                    target: 10,
                }),
                wish: None,
            });
            data.process_routine(RoutinePart::Commissions(DailyCommissions {
                total: 4,
                finished: Some(4),
            }));
            data.process_routine(RoutinePart::Abyss(AbyssPeriod {
                start: 1_754_000_000,
                end: 1_756_592_000,
                stars: 30,
                max_stars: 36,
            }));
            data.process_routine(RoutinePart::Expeditions(vec![Expedition {
                avatar_guid: guid(4),
                state: 1,
                expedition_id: 202,
                hours: 20,
                start_time: 1_755_990_000,
                shorten_ratio: 0.0,
            }]));
            data.process_routine(RoutinePart::Home(HomeResources {
                realm_currency: 1_800,
                realm_currency_limit: 2_400,
            }));
            data.process_routine(RoutinePart::Welkin(30));
        }
        data
    }

    fn golden_json(data: &PlayerData) -> String {
        let mut report = ExportReport::default();
        // Without the guids live sync adds (see the test after these).
        let settings = ExportSettings {
            item_guids: false,
            ..settings()
        };
        let good = data.build_good(&settings, &mut report, GOLDEN_TIMESTAMP_MS);
        assert!(report.is_empty(), "{}", report.summary());
        serde_json::to_string(&good).unwrap()
    }

    /// The GOOD part of an export, byte for byte, with the Leyline version
    /// after `source` (the one key of Teyvat.me's own every export has). A
    /// change here is a change to what Genshin Optimizer, the old backend and
    /// the tracker all read.
    const GOLDEN_GOOD: &str = concat!(
        r#"{"format":"GOOD","version":3,"source":"Teyvat.me","leyline":1,"#,
        r#""characters":[{"key":"HuTao","level":90,"constellation":0,"ascension":6,"#,
        r#""talent":{"auto":10,"skill":9,"burst":8}}],"#,
        r#""artifacts":[{"setKey":"CrimsonWitchOfFlames","slotKey":"flower","level":20,"#,
        r#""rarity":5,"mainStatKey":"hp","location":"HuTao","lock":true,"#,
        r#""substats":[{"key":"critRate_","value":7.8,"initialValue":3.9},"#,
        r#"{"key":"critDMG_","value":7.8,"initialValue":7.8}],"#,
        r#""totalRolls":3,"astralMark":false,"elixirCrafted":false,"unactivatedSubstats":[],"#,
        // Teyvat.me's roll list: in every export, with or without the extras.
        r#""gi_rolls":"041404"}],"#,
        r#""weapons":[{"key":"StaffOfHoma","level":90,"ascension":6,"refinement":1,"#,
        r#""location":"HuTao","lock":true}],"#,
        r#""materials":{"HerosWit":12},"gi_achievements":[80014],"timestamp":1756000000000}"#,
    );

    /// What the extras append after the last GOOD field.
    const GOLDEN_EXTRAS: &str = concat!(
        r#","gi_player":{"uid":800123456,"ar":60,"arExp":0,"wl":8,"wlLimit":9,"#,
        r#""storyKeys":3,"maxStamina":24000,"#,
        r#""gameData":"792978e5503ecfba73dcb3562ed44a0d35a2abe2"},"#,
        r#""gi_achievement_times":{"80014":1650000000},"#,
        r#""gi_characters":{"HuTao":{"friendship":10,"obtainedAt":1646092800,"friendshipExp":0}},"#,
        r#""gi_anecdotes":{"anecdotes":{"100001":{"state":3,"finishCount":1},"#,
        r#""101604":{"state":0,"finishCount":3}},"unlockedAreas":[1,2],"#,
        r#""reward":{"index":0,"progress":1,"target":10}},"#,
        r#""gi_tasks":{"commissions":{"finished":4,"total":4},"#,
        r#""abyss":{"start":1754000000,"end":1756592000,"stars":30,"maxStars":36},"#,
        r#""expeditions":[{"character":"HuTao","id":202,"start":1755990000,"hours":20,"#,
        r#""doneAt":1756062000}],"realm":{"value":1800,"limit":2400},"welkin":{"days":30}}}"#,
    );

    #[test]
    fn the_good_part_of_an_export_is_byte_identical_with_and_without_the_extras() {
        let without = golden_json(&golden_player_data(false));
        assert_eq!(without, GOLDEN_GOOD);

        let with = golden_json(&golden_player_data(true));
        let good_part = GOLDEN_GOOD.strip_suffix('}').unwrap();
        assert_eq!(with, format!("{good_part}{GOLDEN_EXTRAS}"));
    }

    #[test]
    fn a_tracker_export_names_each_item_by_its_guid_and_is_otherwise_the_same() {
        let data = golden_player_data(false);
        let mut report = ExportReport::default();
        let mut good = data.build_good(&settings(), &mut report, GOLDEN_TIMESTAMP_MS);
        for guid in good
            .artifacts
            .iter()
            .map(|a| &a.gi_guid)
            .chain(good.weapons.iter().map(|w| &w.gi_guid))
        {
            let guid = guid.as_deref().expect("every item has its guid");
            assert!(guid.parse::<u64>().is_ok_and(|guid| guid != 0), "{guid}");
        }
        // A Genshin Optimizer export carries none.
        let optimizer = data.build_good(&ExportSettings::default(), &mut report, 0);
        assert!(optimizer.weapons.iter().all(|w| w.gi_guid.is_none()));
        assert!(optimizer.artifacts.iter().all(|a| a.gi_guid.is_none()));
        // A Genshin Optimizer export has no item EXP either.
        assert!(optimizer.weapons.iter().all(|w| w.gi_exp.is_none()));
        assert!(optimizer.artifacts.iter().all(|a| a.gi_exp.is_none()));
        // Without them, byte for byte the golden export.
        good.artifacts
            .iter_mut()
            .for_each(|a| (a.gi_guid, a.gi_exp) = (None, None));
        good.weapons
            .iter_mut()
            .for_each(|w| (w.gi_guid, w.gi_exp) = (None, None));
        assert_eq!(serde_json::to_string(&good).unwrap(), GOLDEN_GOOD);
    }

    #[test]
    fn dropping_the_extras_from_an_export_leaves_exactly_its_good_part() {
        // A full login, currencies included, so `materials` has several
        // entries: hash order is only stable within one map, so this compares
        // one export against itself with the extras taken off.
        let mut data = golden_player_data(true);
        data.process_properties(&login_properties());

        let mut report = ExportReport::default();
        let mut good = data.build_good(&settings(), &mut report, GOLDEN_TIMESTAMP_MS);
        assert!(good.gi_player.is_some());
        assert!(good.gi_achievement_times.is_some());
        assert!(good.gi_characters.is_some());
        assert!(good.gi_anecdotes.is_some());
        assert!(good.gi_tasks.is_some());
        let with = serde_json::to_string(&good).unwrap();

        good.gi_player = None;
        good.gi_achievement_times = None;
        good.gi_characters = None;
        good.gi_anecdotes = None;
        good.gi_tasks = None;
        let without = serde_json::to_string(&good).unwrap();

        let good_part = without.strip_suffix('}').unwrap();
        assert!(with.starts_with(good_part), "{with}\n{without}");
        assert!(with[good_part.len()..].starts_with(r#","gi_player":"#));
    }

    // -- gi_tasks ----------------------------------------------------------------

    fn expedition(guid: u64, state: u32, start_time: u32) -> Expedition {
        Expedition {
            avatar_guid: guid,
            state,
            expedition_id: 301,
            hours: 20,
            start_time,
            shorten_ratio: 0.25,
        }
    }

    #[test]
    fn nothing_of_the_routine_captured_means_no_gi_tasks_key() {
        let mut data = player_data();
        data.process_properties(&login_properties());
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert!(json.as_object().unwrap().get("gi_tasks").is_none());
    }

    #[test]
    fn only_who_is_out_is_exported_and_a_count_not_told_apart_is_left_out() {
        let mut data = player_data();
        let start = (NOW_SECS - 3_600) as u32;
        data.process_routine(RoutinePart::Expeditions(vec![
            expedition(1 << 40, 1, start),
            expedition(2 << 40, 0, start - 86_400),
            expedition(3 << 40, 2, start - 86_400),
        ]));
        data.process_routine(RoutinePart::Commissions(DailyCommissions {
            total: 4,
            finished: None,
        }));

        let tasks = data.export_tasks(NOW_SECS).unwrap();
        assert_eq!(tasks.commissions, None);
        let out = tasks.expeditions.unwrap();
        assert_eq!(out.len(), 2);
        // Sorted by when they are done; no roster, so no character.
        assert_eq!(out[0].start, start - 86_400);
        assert_eq!(out[1].done_at, start + 15 * 3_600);
        assert!(out.iter().all(|e| e.character.is_none()));
    }

    #[test]
    fn an_empty_expedition_list_says_nobody_is_out() {
        let mut data = player_data();
        data.process_routine(RoutinePart::Expeditions(vec![expedition(
            1 << 40,
            0,
            1_700_000_000,
        )]));
        let json = serde_json::to_value(data.export_tasks(NOW_SECS)).unwrap();
        assert_eq!(json, serde_json::json!({ "expeditions": [] }));
    }

    #[test]
    fn the_expedition_screen_says_who_was_collected_and_who_was_sent() {
        // Issue #67: back and waiting, then collected with the full notify
        // not sent again; the screen's list is what says so.
        let start = (NOW_SECS - 30 * 3_600) as u32;
        let mut data = player_data();
        data.process_routine(RoutinePart::Expeditions(vec![
            expedition(1 << 40, 2, start),
            expedition((1 << 40) + 1, 2, start),
            expedition((1 << 40) + 2, 0, start),
        ]));
        let out = |data: &PlayerData| data.export_tasks(NOW_SECS).unwrap().expeditions.unwrap();
        assert_eq!(out(&data).len(), 2);
        // One collected.
        data.process_routine(RoutinePart::ExpeditionsOut(vec![expedition(
            (1 << 40) + 1,
            2,
            start,
        )]));
        assert_eq!(out(&data).len(), 1);
        // Every reward collected.
        data.process_routine(RoutinePart::ExpeditionsOut(Vec::new()));
        assert!(out(&data).is_empty());
        // Sent again, one of them a character never held.
        let now = NOW_SECS as u32;
        data.process_routine(RoutinePart::ExpeditionsOut(vec![
            expedition(1 << 40, 1, now),
            expedition((1 << 40) + 9, 1, now),
        ]));
        let sent = out(&data);
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|e| e.start == now));
        // One more sent: the others stay out.
        data.process_routine(RoutinePart::ExpeditionsSent(vec![expedition(
            (1 << 40) + 2,
            1,
            now,
        )]));
        assert_eq!(out(&data).len(), 3);
    }

    #[test]
    fn an_abyss_period_from_the_future_is_left_out() {
        let mut data = player_data();
        let start = (NOW_SECS + CLOCK_SLACK_SECS + 1) as u32;
        data.process_routine(RoutinePart::Abyss(AbyssPeriod {
            start,
            end: start + 86_400 * 30,
            stars: 9,
            max_stars: 36,
        }));
        data.process_routine(RoutinePart::Welkin(12));
        let tasks = data.export_tasks(NOW_SECS).unwrap();
        assert_eq!(tasks.abyss, None);
        assert_eq!(tasks.welkin, Some(good::GiWelkin { days: 12 }));
    }

    #[test]
    fn the_resin_clock_follows_resin_spent_down_to_none() {
        let mut data = player_data();
        let next_at = (NOW_SECS + 200) as u32;
        let resin = |data: &PlayerData| data.export_tasks(NOW_SECS).and_then(|t| t.resin);
        data.set_clock(NOW_SECS);
        data.process_properties(&HashMap::from([(PROP_RESIN.id, 40)]));
        data.process_routine(RoutinePart::Resin(ResinClock {
            next_at,
            values: vec![40, 2],
        }));
        assert_eq!(resin(&data), Some(good::GiResin { value: 40, next_at }));
        // The last 40 are spent. The game's message at 0 leaves the resin
        // out, so no clock is believed: the one held must not go on saying
        // 40 (seen live, 2026-11-20). The next resin's time stands.
        data.process_properties(&HashMap::from([(PROP_RESIN.id, 0)]));
        data.process_routine(RoutinePart::Resin(ResinClock {
            next_at,
            values: vec![2],
        }));
        assert_eq!(resin(&data), Some(good::GiResin { value: 0, next_at }));
        // A refill: the same clock, the new resin.
        data.process_properties(&HashMap::from([(PROP_RESIN.id, 60)]));
        assert_eq!(resin(&data), Some(good::GiResin { value: 60, next_at }));
        // Once the clock's time has passed it says nothing of the new
        // resin: it goes, and gi_player.resin alone is exported.
        data.set_clock(NOW_SECS + 300);
        data.process_properties(&HashMap::from([(PROP_RESIN.id, 20)]));
        assert_eq!(resin(&data), None);
        // The game's next clock is taken as before.
        data.process_routine(RoutinePart::Resin(ResinClock {
            next_at: next_at + 480,
            values: vec![20, 2],
        }));
        assert_eq!(
            resin(&data),
            Some(good::GiResin {
                value: 20,
                next_at: next_at + 480
            })
        );
    }

    #[test]
    fn a_resin_clock_is_kept_only_beside_the_resin_held() {
        let mut data = player_data();
        let clock = |values: Vec<u32>| {
            RoutinePart::Resin(ResinClock {
                next_at: (NOW_SECS + 200) as u32,
                values,
            })
        };
        data.set_clock(NOW_SECS);
        // Before the player properties it waits for them, then counts.
        data.process_routine(clock(vec![2, 124]));
        assert_eq!(data.export_tasks(NOW_SECS), None);
        data.process_properties(&HashMap::from([(PROP_RESIN.id, 124)]));
        assert!(data.export_tasks(NOW_SECS).unwrap().resin.is_some());
        data.reset();
        data.process_properties(&HashMap::from([(PROP_RESIN.id, 124)]));
        data.process_routine(clock(vec![7, 3]));
        assert_eq!(data.export_tasks(NOW_SECS), None);
        // A time that is not the next 8 minutes' is another message's.
        data.process_routine(RoutinePart::Resin(ResinClock {
            next_at: (NOW_SECS + 3_600) as u32,
            values: vec![124, 2],
        }));
        assert_eq!(data.export_tasks(NOW_SECS), None);
        // Either order: the number that is the resin held is the resin.
        data.process_routine(clock(vec![2, 124]));
        assert_eq!(
            data.export_tasks(NOW_SECS).unwrap().resin,
            Some(good::GiResin {
                value: 124,
                next_at: (NOW_SECS + 200) as u32,
            })
        );
    }

    #[test]
    fn the_epitomized_path_names_its_weapon_by_good_key_or_is_left_out() {
        let path = RoutinePart::WishPath(EpitomizedPath {
            item_id: 13501,
            points: 1,
            max_points: 1,
        });
        let mut unknown = player_data();
        unknown.process_routine(path.clone());
        assert_eq!(unknown.export_tasks(NOW_SECS), None);

        let mut data = PlayerData::new(
            TestGameData {
                weapon_map: r#""13501": {"name": "Staff of Homa", "rarity": 5}"#,
                ..Default::default()
            }
            .build(),
        );
        data.process_routine(path);
        assert_eq!(
            data.export_tasks(NOW_SECS).unwrap().wish_path,
            Some(good::GiWishPath {
                weapon: "StaffOfHoma".to_string(),
                points: 1,
                max: 1,
            })
        );
    }

    // -- gi_exploration ----------------------------------------------------------

    fn explorer() -> PlayerData {
        let mut data = PlayerData::new(
            TestGameData {
                exploration: r#""cities": [1, 2, 3, 4, 5, 6, 99], "reputation_cities": [1, 2, 3],
                    "offerings": [1, 2, 3, 4, 5, 6], "areas": [1, 2, 6],
                    "scene_points": {"3": [7, 12, 20, 31, 40]}"#,
                ..Default::default()
            }
            .build(),
        );
        // The account's UID, from an item guid's top half.
        let mut item = Item::new();
        item.guid = (812_345_678_u64 << 32) | 5;
        item.item_id = 104_001;
        item.mut_material().count = 1;
        data.process_items(&[item]);
        data
    }

    fn record(fields: &[(u32, u64)]) -> teyvatme_protocol::Record {
        teyvatme_protocol::Record {
            varints: fields.iter().copied().collect(),
            lists: BTreeMap::new(),
        }
    }

    fn records(rows: &[&[(u32, u64)]]) -> RecordsMessage {
        RecordsMessage {
            records: rows.iter().map(|r| record(r)).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn statues_offerings_and_reputation_are_told_apart_by_their_ids() {
        let mut data = explorer();
        // {level 5, city 7, oculi 3}, field numbers as in 7.1 (any would do).
        let statues = records(&[
            &[(5, 10), (7, 1)],
            &[(5, 10), (7, 2)],
            &[(5, 7), (7, 3)],
            &[(5, 4), (7, 99), (3, 2)],
        ]);
        assert_eq!(
            data.apply_exploration(&statues),
            Some(ExplorationPart::Statues)
        );
        // Natlan's tribal chapters look alike (ids 1-18, a state, a start
        // time) but list no rewards taken.
        let chapters = records(&[
            &[(1, 1), (2, 4), (3, 1_724_702_400)],
            &[(1, 2), (2, 4)],
            &[(1, 3), (2, 4)],
        ]);
        assert_eq!(data.apply_exploration(&chapters), None);
        let mut offerings = records(&[
            &[(1, 1), (10, 12)],
            &[(1, 2), (10, 50), (14, 1)],
            &[(1, 3), (10, 1)],
        ]);
        // {id 1, level 10, rewards taken 7}.
        offerings.records[0].lists.insert(7, (1..=12).collect());
        assert_eq!(
            data.apply_exploration(&offerings),
            Some(ExplorationPart::Offerings)
        );
        let reputation = records(&[&[(1, 1), (14, 8)], &[(1, 2), (14, 10)]]);
        assert_eq!(
            data.apply_exploration(&reputation),
            Some(ExplorationPart::Reputation)
        );
        let json = serde_json::to_value(data.export_exploration()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "statues": {
                    "1": {"level": 10, "oculi": 0},
                    "2": {"level": 10, "oculi": 0},
                    "3": {"level": 7, "oculi": 0},
                    "99": {"level": 4, "oculi": 2}
                },
                "offerings": { "1": 12, "2": 50, "3": 1 },
                "reputation": { "1": 8, "2": 10 },
            })
        );
        // Ids the game data doesn't list, a repeated id, a level out of range: none of them.
        for other in [
            records(&[
                &[(5, 10), (7, 1)],
                &[(5, 10), (7, 8)],
                &[(5, 1), (7, 2)],
                &[(5, 4), (7, 99)],
            ]),
            records(&[
                &[(5, 10), (7, 1)],
                &[(5, 10), (7, 1)],
                &[(5, 1), (7, 2)],
                &[(5, 4), (7, 99)],
            ]),
            records(&[&[(1, 1), (14, 80)], &[(1, 2), (14, 10)]]),
        ] {
            assert_eq!(data.apply_exploration(&other), None, "{other:?}");
        }
    }

    #[test]
    fn exploration_points_and_the_map_are_read_from_their_lists() {
        let mut data = explorer();
        let explore = RecordsMessage {
            lists: BTreeMap::from([(4, vec![1, 2, 6]), (10, vec![278, 175, 1_402])]),
            ..Default::default()
        };
        assert_eq!(
            data.apply_exploration(&explore),
            Some(ExplorationPart::Explore)
        );
        let map = |uid: u64, scene: u64| RecordsMessage {
            varints: BTreeMap::from([(8, uid), (11, scene)]),
            lists: BTreeMap::from([(6, vec![7, 12, 20, 31]), (3, vec![40]), (12, vec![1, 2])]),
            ..Default::default()
        };
        assert_eq!(
            data.apply_exploration(&map(812_345_678, 3)),
            Some(ExplorationPart::ScenePoints(3))
        );
        // Someone else's map, or a scene without points in the game data.
        assert_eq!(data.apply_exploration(&map(812_345_679, 3)), None);
        assert_eq!(data.apply_exploration(&map(812_345_678, 5)), None);
        let json = serde_json::to_value(data.export_exploration()).unwrap();
        assert_eq!(
            json["explore"],
            serde_json::json!({ "1": 278, "2": 175, "6": 1_402 })
        );
        assert_eq!(
            json["scenes"],
            serde_json::json!({ "3": { "points": [7, 12, 20, 31], "areas": [1, 2] } })
        );
    }

    #[test]
    fn a_level_left_out_is_zero() {
        let mut data = explorer();
        // Offering 4 never levelled: its id alone (protobuf drops a 0).
        let mut offerings = records(&[
            &[(1, 1), (10, 12)],
            &[(1, 2), (10, 50), (14, 1)],
            &[(1, 3), (10, 1)],
            &[(1, 4)],
        ]);
        offerings.records[0].lists.insert(7, (1..=12).collect());
        assert_eq!(
            data.apply_exploration(&offerings),
            Some(ExplorationPart::Offerings)
        );
        // City 3's reputation not started.
        let reputation = records(&[&[(1, 1), (14, 8)], &[(1, 2), (14, 10)], &[(1, 3)]]);
        assert_eq!(
            data.apply_exploration(&reputation),
            Some(ExplorationPart::Reputation)
        );
        let json = serde_json::to_value(data.export_exploration()).unwrap();
        assert_eq!(
            json["offerings"],
            serde_json::json!({ "1": 12, "2": 50, "3": 1, "4": 0 })
        );
        assert_eq!(
            json["reputation"],
            serde_json::json!({ "1": 8, "2": 10, "3": 0 })
        );
        // Nothing levelled at all: no level to tell, not believed.
        let bare = records(&[&[(1, 1)], &[(1, 2)], &[(1, 3)]]);
        assert_eq!(data.apply_exploration(&bare), None);
    }

    #[test]
    fn another_players_world_is_not_kept() {
        use teyvatme_protocol::SceneRequest;
        let mut data = PlayerData::new(
            TestGameData {
                exploration: r#""cities": [1, 2, 3, 4], "reputation_cities": [1],
                    "offerings": [1], "areas": [1, 2, 6],
                    "scene_points": {"3": [7, 12, 20, 31, 40], "5": [1], "6": [2]}"#,
                ..Default::default()
            }
            .build(),
        );
        let mut item = Item::new();
        item.guid = (812_345_678_u64 << 32) | 5;
        item.item_id = 104_001;
        item.mut_material().count = 1;
        data.process_items(&[item]);
        let ask = |data: &mut PlayerData, command: u16, owner: u32, scenes: &[u32]| {
            for scene in scenes {
                data.note_scene_request(
                    command,
                    SceneRequest {
                        owner,
                        scene: *scene,
                    },
                );
            }
        };
        let statues = |level: u64| {
            records(&[
                &[(5, level), (7, 1)],
                &[(5, level), (7, 2)],
                &[(5, level), (7, 3)],
            ])
        };
        let explore = |points: u64| RecordsMessage {
            lists: BTreeMap::from([(4, vec![1, 2, 6]), (10, vec![points, 175, 1_402])]),
            ..Default::default()
        };
        let map = RecordsMessage {
            varints: BTreeMap::from([(11, 3)]),
            lists: BTreeMap::from([(6, vec![7, 12, 20, 31]), (3, vec![40])]),
            ..Default::default()
        };
        // At login, the player's own world.
        ask(&mut data, 1649, 812_345_678, &[3, 5, 6]);
        assert_eq!(
            data.apply_exploration(&statues(10)),
            Some(ExplorationPart::Statues)
        );
        assert_eq!(
            data.apply_exploration(&explore(278)),
            Some(ExplorationPart::Explore)
        );
        // Another request naming another player once (7.1's 5753), or about
        // a scene without points: no change.
        ask(&mut data, 5753, 811_111_111, &[3]);
        ask(&mut data, 1649, 811_111_111, &[7]);
        assert_eq!(
            data.apply_exploration(&statues(10)),
            Some(ExplorationPart::Statues)
        );
        // Co-op: the client asks about the host's scenes; the replies are
        // the host's.
        ask(&mut data, 1649, 811_111_111, &[3, 5, 6]);
        assert_eq!(data.apply_exploration(&statues(4)), None);
        assert_eq!(data.apply_exploration(&explore(999)), None);
        assert_eq!(data.apply_exploration(&map), None);
        let json = serde_json::to_value(data.export_exploration()).unwrap();
        assert_eq!(json["statues"]["1"]["level"], 10);
        assert_eq!(json["explore"]["1"], 278);
        assert!(json.get("scenes").is_none());
        // Back home: the first request says so.
        ask(&mut data, 1649, 812_345_678, &[3]);
        assert_eq!(
            data.apply_exploration(&map),
            Some(ExplorationPart::ScenePoints(3))
        );
    }

    #[test]
    fn reset_forgets_the_routine() {
        let mut data = player_data();
        data.process_routine(RoutinePart::Welkin(12));
        assert!(!data.is_empty());
        data.reset();
        assert!(data.is_empty());
        assert_eq!(data.export_tasks(NOW_SECS), None);
    }

    // -- commission progress and resin spent -------------------------------------------

    const DAILY_DATA: u16 = 2_841;
    const WEATHER: u16 = 29_947;

    fn progress(reward_id: u32, counts: &[u32]) -> CommissionProgress {
        CommissionProgress {
            reward_id,
            counts: counts.to_vec(),
        }
    }

    fn list(finished: Option<u32>) -> RoutinePart {
        RoutinePart::Commissions(DailyCommissions { total: 4, finished })
    }

    fn exported_commissions(data: &PlayerData) -> Option<good::GiCommissions> {
        data.export_tasks(NOW_SECS)
            .and_then(|tasks| tasks.commissions)
    }

    #[test]
    fn commission_progress_is_believed_once_it_agreed_with_the_list_three_times() {
        let mut data = player_data();
        // Before the list: nothing to check it against.
        assert!(!data.apply_commission_progress(DAILY_DATA, &progress(3_456, &[2])));
        data.process_routine(list(Some(2)));
        for _ in 0..2 {
            assert!(!data.apply_commission_progress(DAILY_DATA, &progress(3_456, &[2])));
        }
        // A weather notify of the same shape that agreed once, then fell.
        assert!(!data.apply_commission_progress(WEATHER, &progress(1_234, &[2])));
        assert!(!data.apply_commission_progress(WEATHER, &progress(1_234, &[1])));
        // The third agreement teaches it (nothing changed: 2 of 4, which the
        // list already said, and so not taken).
        assert!(!data.apply_commission_progress(DAILY_DATA, &progress(3_456, &[2])));
        // Progress the list never said, then the reward.
        assert!(data.apply_commission_progress(DAILY_DATA, &progress(3_456, &[3])));
        assert_eq!(
            exported_commissions(&data),
            Some(good::GiCommissions {
                finished: 3,
                total: 4,
                claimed: Some(false),
            })
        );
        assert!(data.apply_commission_progress(DAILY_DATA, &progress(3_456, &[4, 1])));
        assert_eq!(
            exported_commissions(&data).and_then(|c| c.claimed),
            Some(true)
        );
        // Others of the shape are still not believed; nor a different id.
        assert!(!data.apply_commission_progress(WEATHER, &progress(1_234, &[2])));
        assert!(!data.apply_commission_progress(DAILY_DATA, &progress(3_457, &[])));
        // A new day: 0, and the next login's list (count not told apart) keeps it.
        assert!(data.apply_commission_progress(DAILY_DATA, &progress(3_456, &[])));
        data.process_routine(list(None));
        assert_eq!(
            exported_commissions(&data),
            Some(good::GiCommissions {
                finished: 0,
                total: 4,
                claimed: Some(false),
            })
        );
        // What was learned outlives a new login.
        data.reset();
        data.process_routine(list(Some(1)));
        assert!(data.apply_commission_progress(DAILY_DATA, &progress(3_456, &[2])));
    }

    #[test]
    fn a_commission_candidate_whose_count_falls_is_never_learned() {
        let mut data = player_data();
        data.process_routine(list(Some(3)));
        data.apply_commission_progress(WEATHER, &progress(1_234, &[3]));
        data.apply_commission_progress(WEATHER, &progress(1_234, &[2]));
        for _ in 0..5 {
            assert!(!data.apply_commission_progress(WEATHER, &progress(1_234, &[3])));
        }
        assert_eq!(
            exported_commissions(&data).map(|c| (c.finished, c.claimed)),
            Some((3, Some(false)))
        );
    }

    /// Paimon's Bargains' Fates in 7.1's `GetShopRsp` layout (see the
    /// protocol crate's shop module), `bought` by goods id.
    fn bargains_rsp(bought: &[(u64, u64)]) -> Vec<u8> {
        fn varint(mut value: u64, out: &mut Vec<u8>) {
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    return;
                }
                out.push(byte | 0x80);
            }
        }
        let v = |tag: u64, value: u64| {
            let mut out = Vec::new();
            varint(tag << 3, &mut out);
            varint(value, &mut out);
            out
        };
        let b = |tag: u64, payload: &[u8]| {
            let mut out = Vec::new();
            varint((tag << 3) | 2, &mut out);
            varint(payload.len() as u64, &mut out);
            out.extend_from_slice(payload);
            out
        };
        let goods = |id: u64, item: u64, currency: u64, cost: u64| {
            let mut out = [
                v(1, 99),
                b(2, &[v(1, item), v(2, 1)].concat()),
                v(5, id),
                b(8, &[v(1, currency), v(2, cost)].concat()),
                v(11, 1),
                v(14, 5),
            ]
            .concat();
            if let Some((_, n)) = bought.iter().find(|(g, _)| *g == id) {
                out.extend(v(13, *n));
            }
            out
        };
        let shop: Vec<u8> = [
            goods(102003, 223, 221, 5),
            goods(102004, 224, 221, 5),
            goods(102501, 223, 222, 75),
            goods(102502, 224, 222, 75),
        ]
        .iter()
        .flat_map(|g| b(4, g))
        .collect();
        [b(9, &shop), v(7, 1001)].concat()
    }

    #[test]
    fn the_transformer_exports_its_last_use_and_when_it_is_ready() {
        let mut data = PlayerData::new(TestGameData::default().build());
        data.set_clock(NOW_SECS);
        let transformer =
            |data: &PlayerData| data.export_tasks(NOW_SECS).and_then(|t| t.transformer);
        assert_eq!(transformer(&data), None);
        // The login's state.
        let used = (NOW_SECS - 3 * 86_400) as u32;
        data.process_routine(RoutinePart::Transformer(TransformerState {
            used_at: used,
            cooldown: 597_600,
        }));
        assert_eq!(
            transformer(&data),
            Some(good::GiTransformer {
                used_at: used,
                ready_at: used + 597_600,
            })
        );
        // A use later in the session restarts the recharge.
        let now = (NOW_SECS - 60) as u32;
        data.process_routine(RoutinePart::TransformerUsed(now));
        assert_eq!(transformer(&data).map(|t| t.ready_at), Some(now + 597_600));
        // A time that can't be (ahead of the clock) is left out.
        data.process_routine(RoutinePart::TransformerUsed((NOW_SECS + 2 * 86_400) as u32));
        assert_eq!(transformer(&data), None);
    }

    #[test]
    fn paimons_bargains_export_its_fates_and_take_purchases() {
        let game_data = TestGameData {
            material_map: r#""221": "Masterless Starglitter", "222": "Masterless Stardust",
                             "223": "Intertwined Fate", "224": "Acquaint Fate""#,
            ..Default::default()
        };
        let mut data = PlayerData::new(game_data.build());
        data.set_clock(NOW_SECS - 600);
        let read = |bytes: &[u8]| {
            teyvatme_protocol::read_bargains(&teyvatme_protocol::matches_shop_goods(bytes).unwrap())
                .unwrap()
        };
        data.process_routine(RoutinePart::Bargains(read(&bargains_rsp(&[(102501, 2)]))));
        let bargains = |data: &PlayerData| data.export_tasks(NOW_SECS).and_then(|t| t.bargains);
        let found = bargains(&data).unwrap();
        assert_eq!(found.at, (NOW_SECS - 600) as u32);
        assert!(found.bought);
        let stock: Vec<(&str, &str, u32, u32, Option<u32>)> = found
            .fates
            .iter()
            .map(|f| {
                (
                    f.item.as_str(),
                    f.currency.as_str(),
                    f.cost,
                    f.bought,
                    f.limit,
                )
            })
            .collect();
        assert_eq!(
            stock,
            vec![
                ("IntertwinedFate", "MasterlessStarglitter", 5, 0, Some(5)),
                ("AcquaintFate", "MasterlessStarglitter", 5, 0, Some(5)),
                ("IntertwinedFate", "MasterlessStardust", 75, 2, Some(5)),
                ("AcquaintFate", "MasterlessStardust", 75, 0, Some(5)),
            ]
        );
        // A purchase of Acquaint Fates for Starglitter, later.
        data.set_clock(NOW_SECS);
        let shop = bargains_rsp(&[(102004, 3)]);
        let goods = teyvatme_protocol::matches_shop_goods(&shop).unwrap();
        let bought: Vec<_> = goods
            .into_iter()
            .filter(|g| g.varints.get(&5) == Some(&102004))
            .collect();
        assert!(data.apply_bargains_purchase(&bought));
        let found = bargains(&data).unwrap();
        assert_eq!(found.at, NOW_SECS as u32);
        assert_eq!(found.fates[1].bought, 3);
    }

    #[test]
    fn resin_spent_keeps_when_the_game_first_said_it() {
        let mut data = player_data();
        let week = |spent, day| {
            RoutinePart::ResinSpent(WeekResin {
                day,
                spent,
                done_days: vec![1],
            })
        };
        data.set_clock(NOW_SECS - 600);
        data.process_routine(week(160, 2));
        data.set_clock(NOW_SECS);
        // Re-sent with every scene: still the first time.
        data.process_routine(week(160, 2));
        let spent = |data: &PlayerData| data.export_tasks(NOW_SECS).and_then(|t| t.resin_spent);
        assert_eq!(
            spent(&data),
            Some(good::GiResinSpent {
                value: 160,
                day: 2,
                at: (NOW_SECS - 600) as u32,
            })
        );
        data.process_routine(week(200, 2));
        assert_eq!(
            spent(&data).map(|s| (s.value, s.at)),
            Some((200, NOW_SECS as u32))
        );
    }

    // -- gi_collections ---------------------------------------------------------------

    /// Three Radiant Spincrystals (music 101, 102, 9910) in the game data.
    fn collector() -> PlayerData {
        PlayerData::new(
            TestGameData {
                spincrystals: r#""101": 141001, "102": 141002, "9910": 141306"#,
                ..Default::default()
            }
            .build(),
        )
    }

    fn music_list(ids: &[u64]) -> RecordsMessage {
        RecordsMessage {
            lists: BTreeMap::from([(15, ids.to_vec())]),
            ..Default::default()
        }
    }

    #[test]
    fn the_parent_quests_export_with_active_left_out_when_empty() {
        let mut data = player_data();
        let quests = |finished: Vec<u32>, active: Vec<u32>| {
            CollectionPart::Quests(teyvatme_protocol::ParentQuests { finished, active })
        };
        let exported = |data: &PlayerData| {
            serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap()
                ["gi_collections"]["quests"]
                .clone()
        };
        data.process_collection(quests(vec![1001, 1002], vec![1003]));
        assert_eq!(
            exported(&data),
            serde_json::json!({"finished": [1001, 1002], "active": [1003]})
        );
        // The next login's list replaces it.
        data.process_collection(quests(vec![1001, 1002, 1003], vec![]));
        assert_eq!(
            exported(&data),
            serde_json::json!({"finished": [1001, 1002, 1003]})
        );
    }

    #[test]
    fn a_quest_update_moves_the_held_list_and_never_back() {
        let update = |finished: Vec<u32>, active: Vec<u32>| teyvatme_protocol::ParentQuests {
            finished,
            active,
        };
        let mut data = player_data();
        // Nothing to apply it to before the login's list.
        assert_eq!(data.apply_quest_update(&update(vec![1003], vec![])), (0, 0));
        data.process_collection(CollectionPart::Quests(update(
            vec![1001, 1002],
            vec![1003, 1005],
        )));
        // An active quest finished, a new one accepted.
        assert_eq!(
            data.apply_quest_update(&update(vec![1003], vec![1004])),
            (1, 1)
        );
        let held = data.collections.quests.clone().unwrap();
        assert_eq!(held.finished, vec![1001, 1002, 1003]);
        assert_eq!(held.active, vec![1004, 1005]);
        // Re-sent: nothing changes. A finished quest never becomes active again.
        assert_eq!(
            data.apply_quest_update(&update(vec![1003], vec![1004, 1001])),
            (0, 0)
        );
        assert_eq!(
            data.collections.quests.unwrap(),
            update(vec![1001, 1002, 1003], vec![1004, 1005])
        );
    }

    #[test]
    fn the_pot_music_list_exports_its_spincrystals() {
        let mut data = collector();
        // Two Spincrystals among the tracks every Pot has.
        let list = music_list(&[9910, 105, 101, 10001, 10002]);
        assert_eq!(data.apply_collections(&list), Some(2));
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(
            json["gi_collections"],
            serde_json::json!({"spincrystals": [141001, 141306]})
        );
        // The next login's list replaces it.
        assert_eq!(
            data.apply_collections(&music_list(&[101, 102, 105])),
            Some(2)
        );
        assert_eq!(data.spincrystals, Some(vec![141001, 141002]));
    }

    #[test]
    fn other_lone_lists_are_not_the_music_list() {
        let mut data = collector();
        let others = [
            // No Radiant Spincrystal among them.
            music_list(&[105, 10001, 10002, 10003]),
            // Too short (7.1's other messages had lists of one or two).
            music_list(&[101, 105]),
            // Out of the music range (quest ids, guids).
            music_list(&[101, 102, 4_000_101]),
            // Repeats an id.
            music_list(&[101, 101, 102]),
            // Mostly other numbers.
            music_list(&(1_000..1_030).chain([101]).collect::<Vec<_>>()),
            // Beside a lone number, or two lists.
            RecordsMessage {
                varints: BTreeMap::from([(3, 1)]),
                ..music_list(&[101, 102, 105])
            },
            RecordsMessage {
                lists: BTreeMap::from([(1, vec![101, 102, 105]), (2, vec![101, 102, 105])]),
                ..Default::default()
            },
        ];
        for records in &others {
            assert_eq!(data.apply_collections(records), None, "{records:?}");
        }
        assert_eq!(data.spincrystals, None);
        // Without the game data's table nothing can be told apart.
        assert_eq!(
            player_data().apply_collections(&music_list(&[101, 102, 105])),
            None
        );
    }

    #[test]
    fn no_music_list_captured_means_no_gi_collections_key() {
        let json =
            serde_json::to_value(collector().export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert!(json.as_object().unwrap().get("gi_collections").is_none());
    }

    #[test]
    fn reset_forgets_the_spincrystals() {
        let mut data = collector();
        data.apply_collections(&music_list(&[101, 102, 105]))
            .unwrap();
        data.reset();
        assert!(data.is_empty());
    }

    #[test]
    fn a_short_boss_reply_keeps_the_other_bosses() {
        use teyvatme_protocol::{BossList, WeeklyDiscounts};
        let weekly = WeeklyDiscounts {
            used: 1,
            limit: 3,
            cost: 30,
            full_cost: 60,
        };
        let mut data = collector();
        data.process_routine(RoutinePart::Bosses(BossList {
            respawns: BTreeMap::from([(1, vec![10, 20, 30]), (6, vec![40]), (7, vec![50])]),
            weekly: Some(weekly),
        }));
        // In play the game lists only some: their times move, the rest stay.
        data.process_routine(RoutinePart::Bosses(BossList {
            respawns: BTreeMap::from([(6, vec![99]), (8, vec![70])]),
            weekly: None,
        }));
        let held = data.routine.bosses.clone().unwrap();
        assert_eq!(
            held.respawns,
            BTreeMap::from([
                (1, vec![10, 20, 30]),
                (6, vec![99]),
                (7, vec![50]),
                (8, vec![70])
            ])
        );
        assert_eq!(held.weekly, Some(weekly));
        // A reply with the discounts replaces them.
        let used = WeeklyDiscounts { used: 2, ..weekly };
        data.process_routine(RoutinePart::Bosses(BossList {
            respawns: BTreeMap::new(),
            weekly: Some(used),
        }));
        assert_eq!(data.routine.bosses.as_ref().unwrap().weekly, Some(used));
        // A new login starts from nothing.
        data.reset();
        assert_eq!(data.routine.bosses, None);
    }

    #[test]
    fn a_long_session_still_learns_a_new_host() {
        use teyvatme_protocol::SceneRequest;
        let mut data = PlayerData::new(
            TestGameData {
                exploration: r#""cities": [1], "reputation_cities": [1], "offerings": [1],
                    "areas": [1], "scene_points": {"3": [7], "5": [1], "6": [2]}"#,
                ..Default::default()
            }
            .build(),
        );
        let mut item = Item::new();
        item.guid = (812_345_678_u64 << 32) | 5;
        item.item_id = 104_001;
        item.mut_material().count = 1;
        data.process_items(&[item]);
        let ask = |data: &mut PlayerData, owner: u32| {
            for scene in [3, 5, 6] {
                data.note_scene_request(1649, SceneRequest { owner, scene });
            }
        };
        ask(&mut data, 812_345_678);
        assert!(data.world_known() && !data.in_another_world());
        // Many other players named by requests of the same shape (a co-op
        // list), and many hosts visited: far more pairs than are watched.
        for other in 0..200_u32 {
            let scene = 3;
            let owner = 700_000_000 + other;
            data.note_scene_request(5753, SceneRequest { owner, scene });
        }
        assert!(!data.in_another_world());
        for host in 0..100_u32 {
            ask(&mut data, 600_000_000 + host);
            assert!(data.in_another_world(), "host {host}");
            ask(&mut data, 812_345_678);
            assert!(!data.in_another_world(), "home after host {host}");
        }
        // A host who has unlocked one scene is asked about that one alone.
        let scene = 3;
        let owner = 500_000_001;
        data.note_scene_request(1649, SceneRequest { owner, scene });
        assert!(data.in_another_world());
        // A request of another command that never proved itself names
        // nobody's world.
        ask(&mut data, 812_345_678);
        data.note_scene_request(5753, SceneRequest { owner, scene });
        assert!(!data.in_another_world());
    }

    #[test]
    fn a_hosts_boss_list_is_not_kept() {
        use teyvatme_protocol::{BossList, SceneRequest};
        let mut data = PlayerData::new(
            TestGameData {
                exploration: r#""cities": [1], "reputation_cities": [1], "offerings": [1],
                    "areas": [1], "scene_points": {"3": [7], "5": [1], "6": [2]}"#,
                ..Default::default()
            }
            .build(),
        );
        let mut item = Item::new();
        item.guid = (812_345_678_u64 << 32) | 5;
        item.item_id = 104_001;
        item.mut_material().count = 1;
        data.process_items(&[item]);
        let ask = |data: &mut PlayerData, owner: u32| {
            for scene in [3, 5, 6] {
                data.note_scene_request(1649, SceneRequest { owner, scene });
            }
        };
        let list = |time: u32| {
            RoutinePart::Bosses(BossList {
                respawns: BTreeMap::from([(1, vec![time]), (6, vec![time])]),
                weekly: None,
            })
        };
        let own = BTreeMap::from([(1, vec![10]), (6, vec![10])]);
        ask(&mut data, 812_345_678);
        data.process_routine(list(10));
        assert_eq!(data.routine.bosses.as_ref().unwrap().respawns, own);
        // Co-op: the reply is the host's.
        ask(&mut data, 811_111_111);
        data.process_routine(list(99));
        assert_eq!(data.routine.bosses.as_ref().unwrap().respawns, own);
        // Home again.
        ask(&mut data, 812_345_678);
        data.process_routine(list(20));
        assert_eq!(
            data.routine.bosses.as_ref().unwrap().respawns,
            BTreeMap::from([(1, vec![20]), (6, vec![20])])
        );
    }

    #[test]
    fn another_message_in_the_aranara_shape_does_not_replace_the_list() {
        use teyvatme_protocol::AranaraState::{Collectable, Finished, None as Unmet};
        let real: BTreeMap<u32, BTreeMap<u32, _>> = BTreeMap::from([(
            1,
            (1..=13)
                .map(|id| (id, Finished))
                .chain([(14, Collectable)])
                .collect(),
        )]);
        let stray = BTreeMap::from([(2, BTreeMap::from([(2, Unmet)]))]);
        let mut data = collector();
        data.process_collection(CollectionPart::Aranara(21_372, real.clone()));
        data.process_collection(CollectionPart::Aranara(7_828, stray.clone()));
        assert_eq!(data.collections.aranara.as_ref(), Some(&real));
        // The list's own command always replaces it, a shorter list too.
        let fewer = BTreeMap::from([(1, BTreeMap::from([(1, Finished)]))]);
        data.process_collection(CollectionPart::Aranara(21_372, fewer.clone()));
        assert_eq!(data.collections.aranara.as_ref(), Some(&fewer));

        // The stray one first: the real list, longer, takes its place.
        let mut data = collector();
        data.process_collection(CollectionPart::Aranara(7_828, stray.clone()));
        data.process_collection(CollectionPart::Aranara(21_372, real.clone()));
        assert_eq!(data.collections.aranara.as_ref(), Some(&real));
        data.process_collection(CollectionPart::Aranara(7_828, stray.clone()));
        assert_eq!(data.collections.aranara.as_ref(), Some(&real));

        // Handed over by a build that kept no command: an equal list is read.
        let mut data = collector();
        data.process_collection(CollectionPart::Aranara(21_372, real.clone()));
        data.collections.aranara_command = None;
        data.process_collection(CollectionPart::Aranara(7_828, stray));
        assert_eq!(data.collections.aranara.as_ref(), Some(&real));
        let mut moved = real.clone();
        moved.get_mut(&1).unwrap().insert(14, Finished);
        data.process_collection(CollectionPart::Aranara(21_372, moved.clone()));
        assert_eq!(data.collections.aranara.as_ref(), Some(&moved));
    }

    // -- gi_collections (the rest) and gi_wardrobe -------------------------------------

    #[test]
    fn collections_export_in_the_contract_shapes() {
        use teyvatme_protocol::{
            AranaraState, ArchiveTab, DefeatCount, Handbook, HandbookProgress, HandbookState,
            HandbookTarget, TcgCard, TcgCollection, TcgDeck,
        };
        let mut data = player_data();
        data.process_collection(CollectionPart::Archive(BTreeMap::from([
            (ArchiveTab::Books, vec![50_001_001]),
            (ArchiveTab::LivingBeings, vec![20_010_101]),
        ])));
        data.process_collection(CollectionPart::Defeats(BTreeMap::from([
            (
                20_010_101,
                DefeatCount {
                    defeated: 57,
                    captured: 0,
                },
            ),
            (
                28_010_101,
                DefeatCount {
                    defeated: 0,
                    captured: 12,
                },
            ),
        ])));
        let open = HandbookProgress {
            progress: 4,
            total: 11,
            state: HandbookState::InProgress,
        };
        data.process_collection(CollectionPart::Handbook(Handbook {
            chapters: BTreeMap::from([(20_001, open)]),
            targets: BTreeMap::from([(
                60_002,
                HandbookTarget {
                    chapter: 20_001,
                    progress: open,
                },
            )]),
        }));
        data.process_collection(CollectionPart::Aranara(
            21_372,
            BTreeMap::from([(1, BTreeMap::from([(1, AranaraState::Finished)]))]),
        ));
        data.process_collection(CollectionPart::Hangouts(BTreeMap::from([(
            101_401,
            teyvatme_protocol::HangoutChapter {
                state: Some(3),
                endings: BTreeMap::from([
                    (10_140_101, teyvatme_protocol::EndingState::Claimed),
                    (10_140_102, teyvatme_protocol::EndingState::Locked),
                ]),
                pictures: BTreeMap::from([(10_140_101, true), (10_140_102, false)]),
            },
        )])));
        data.process_collection(CollectionPart::Tcg(TcgCollection {
            cards: BTreeMap::from([
                (
                    1101,
                    TcgCard {
                        count: 1,
                        proficiency: 27,
                    },
                ),
                (
                    211_011,
                    TcgCard {
                        count: 2,
                        proficiency: 0,
                    },
                ),
            ]),
            decks: BTreeMap::from([(
                3,
                TcgDeck {
                    name: "Mono Pyro".to_string(),
                    characters: vec![1101],
                    cards: vec![211_011],
                    valid: true,
                },
            )]),
            current_deck: Some(3),
        }));
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(
            json["gi_collections"],
            serde_json::json!({
                "archive": {"books": [50_001_001], "livingBeings": [20_010_101]},
                "defeats": {"20010101": {"defeated": 57}, "28010101": {"defeated": 0, "captured": 12}},
                "handbook": {
                    "chapters": {"20001": {"progress": 4, "total": 11, "state": "open"}},
                    "targets": {"60002": {"progress": 4, "total": 11, "state": "open", "chapter": 20_001}},
                },
                "aranara": {"1": {"1": "finished"}},
                "tcg": {
                    "cards": {"1101": {"count": 1, "proficiency": 27}, "211011": {"count": 2}},
                    "decks": {"3": {"name": "Mono Pyro", "characters": [1101], "cards": [211_011], "valid": true}},
                    "currentDeck": 3,
                },
                "hangouts": {"101401": {
                    "state": "accepted",
                    "endings": {"10140101": "claimed", "10140102": "locked"},
                    "pictures": [10_140_101],
                    "picturesTotal": 2,
                }},
            })
        );
        assert!(json.as_object().unwrap().get("gi_wardrobe").is_none());
    }

    #[test]
    fn the_recipe_list_is_told_apart_by_the_recipe_table() {
        use teyvatme_protocol::Record;
        let mut data = PlayerData::new(
            TestGameData {
                recipes: r#""1001": 5, "1002": 10, "5502": 25"#,
                ..Default::default()
            }
            .build(),
        );
        let recipe = |id: u64, proficiency: u64| Record {
            varints: if proficiency > 0 {
                BTreeMap::from([(4, proficiency), (14, id)])
            } else {
                BTreeMap::from([(14, id)])
            },
            ..Default::default()
        };
        let list = |records: Vec<Record>| RecordsMessage {
            records,
            varints: BTreeMap::from([(1, 3)]),
            ..Default::default()
        };
        let cooked = list(vec![recipe(1001, 5), recipe(1002, 0), recipe(5502, 12)]);
        assert_eq!(data.apply_recipes(&cooked), Some(3));
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(
            json["gi_collections"]["recipes"],
            serde_json::json!({"1001": 5, "1002": 0, "5502": 12})
        );
        // An id the table doesn't know, a repeat, or proficiency past the most:
        // another message.
        for other in [
            list(vec![recipe(1001, 0), recipe(1002, 0), recipe(4242, 0)]),
            list(vec![recipe(1001, 0), recipe(1001, 0), recipe(1002, 0)]),
            list(vec![recipe(1001, 6), recipe(1002, 0), recipe(5502, 0)]),
        ] {
            assert_eq!(data.apply_recipes(&other), None);
        }
    }

    #[test]
    fn recipe_lists_are_told_apart_by_their_tables() {
        let mut data = PlayerData::new(
            TestGameData {
                crafting: r#""combine": [11001, 11002, 11003, 11004, 11005, 11006, 11007, 11008, 11009, 11010, 50001, 50002, 50003, 50004, 50005, 50006],
                    "forge": [11001, 11002, 11003, 11004, 11005, 11006, 11007, 11008, 11009, 11010, 11011],
                    "compound": [1001, 1002, 1003, 1004, 1005, 1006, 1007, 1008, 1009, 1010]"#,
                ..Default::default()
            }
            .build(),
        );
        let lone = |ids: &[u64]| RecordsMessage {
            lists: BTreeMap::from([(2, ids.to_vec())]),
            ..Default::default()
        };
        // Forging: every id is the blacksmith's, a few the bench's too.
        let forge: Vec<u64> = (11_001..=11_011).collect();
        assert_eq!(data.apply_lone_list(&lone(&forge)), Some(LoneList::Forging));
        let compound: Vec<u64> = (1_001..=1_010).collect();
        assert_eq!(
            data.apply_lone_list(&lone(&compound)),
            Some(LoneList::Processing)
        );
        let combine = [
            &(11_001..=11_010).collect::<Vec<_>>()[..],
            &[50_001, 50_002],
        ]
        .concat();
        assert_eq!(
            data.apply_lone_list(&lone(&combine)),
            Some(LoneList::Crafting)
        );
        // Six bonus activity ids the bench shares: too short to be a recipe list.
        assert_eq!(
            data.apply_lone_list(&lone(&[50_001, 50_002, 50_003, 50_004, 50_005, 50_006])),
            None
        );
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(
            json["gi_collections"]["crafting"]["forging"]
                .as_array()
                .unwrap()
                .len(),
            11
        );
    }

    #[test]
    fn owned_namecards_are_the_tables_and_ride_in_the_wardrobe() {
        let table: Vec<String> = (210_001..=210_020).map(|id: u32| id.to_string()).collect();
        let id_tables: &'static str =
            Box::leak(format!(r#""namecards": [{}]"#, table.join(", ")).into_boxed_str());
        let mut data = PlayerData::new(
            TestGameData {
                id_tables,
                ..Default::default()
            }
            .build(),
        );
        let lone = |ids: &[u64]| RecordsMessage {
            lists: BTreeMap::from([(6, ids.to_vec())]),
            ..Default::default()
        };
        let export = |data: &PlayerData| {
            serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap()
        };
        // Nothing seen: no key at all.
        assert!(export(&data)["gi_wardrobe"].get("namecards").is_none());
        // Outfit ids of characters 100-109 sit in the same block: not namecards.
        assert_eq!(
            data.apply_lone_list(&lone(&[210_101, 210_201, 210_301])),
            None
        );
        // Fewer than three, a repeated id, a number beside the list, an id
        // outside the block: none of them.
        assert_eq!(data.apply_lone_list(&lone(&[210_001, 210_002])), None);
        assert_eq!(
            data.apply_lone_list(&lone(&[210_001, 210_002, 210_002])),
            None
        );
        let mut beside = lone(&[210_001, 210_002, 210_003]);
        beside.varints.insert(1, 1);
        assert_eq!(data.apply_lone_list(&beside), None);
        assert_eq!(
            data.apply_lone_list(&lone(&[210_001, 210_002, 211_000])),
            None
        );
        // Two unknown ids in five: under nine in ten.
        assert_eq!(
            data.apply_lone_list(&lone(&[210_001, 210_002, 210_003, 210_500, 210_501])),
            None
        );
        assert!(export(&data)["gi_wardrobe"].get("namecards").is_none());
        // The list, unsorted, with one card the pinned table lacks: kept whole.
        let owned: Vec<u64> = (210_001..=210_010).rev().chain([210_777]).collect();
        assert_eq!(
            data.apply_lone_list(&lone(&owned)),
            Some(LoneList::Namecards)
        );
        let mut expected: Vec<u64> = owned.clone();
        expected.sort_unstable();
        assert_eq!(
            export(&data)["gi_wardrobe"]["namecards"],
            serde_json::json!(expected)
        );
        // A later list replaces it; a reset forgets it.
        assert_eq!(
            data.apply_lone_list(&lone(&[210_003, 210_001, 210_002])),
            Some(LoneList::Namecards)
        );
        assert_eq!(
            export(&data)["gi_wardrobe"]["namecards"],
            serde_json::json!([210_001, 210_002, 210_003])
        );
        data.reset();
        assert!(export(&data)["gi_wardrobe"].get("namecards").is_none());
    }

    #[test]
    fn id_lists_are_told_apart_by_their_tables() {
        let mut data = PlayerData::new(
            TestGameData {
                id_tables: r#""furnishing_sets": [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25],
                    "companion_rewards": [1001, 1002, 1003, 1004, 1005],
                    "domains": [1, 2, 3, 4, 1006, 1112],
                    "npcs_met": [1, 2, 3, 1052, 1053, 1054],
                    "tribal_chapters": [1, 2, 3, 4]"#,
                ..Default::default()
            }
            .build(),
        );
        let lone = |ids: &[u64]| RecordsMessage {
            lists: BTreeMap::from([(1, ids.to_vec())]),
            ..Default::default()
        };
        let sets: Vec<u64> = (1..=22).collect();
        assert_eq!(
            data.apply_lone_list(&lone(&sets)),
            Some(LoneList::FurnishingSets)
        );
        assert_eq!(
            data.apply_lone_list(&lone(&[1003, 1001, 1005])),
            Some(LoneList::CompanionRewards)
        );
        assert_eq!(
            data.apply_lone_list(&lone(&[1, 1006, 1112])),
            Some(LoneList::DomainsCleared)
        );
        assert_eq!(
            data.apply_lone_list(&lone(&[2, 1052, 1054])),
            Some(LoneList::NpcsMet)
        );
        // No namecard table: a list in the namecard block is nobody's.
        assert_eq!(data.apply_lone_list(&lone(&[210001, 210002, 210003])), None);
        // Small ids several tables hold, and a short list of set ids: neither.
        assert_eq!(data.apply_lone_list(&lone(&[1, 2, 3])), None);
        assert_eq!(data.apply_lone_list(&lone(&[5, 6, 7, 8])), None);
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        let collections = &json["gi_collections"];
        assert_eq!(collections["furnishingSets"].as_array().unwrap().len(), 22);
        assert_eq!(
            collections["companionRewards"],
            serde_json::json!([1001, 1003, 1005])
        );
        assert_eq!(collections["npcsMet"], serde_json::json!([2, 1052, 1054]));
        assert_eq!(
            json["gi_exploration"]["domainsCleared"],
            serde_json::json!([1, 1006, 1112])
        );
    }

    #[test]
    fn tribal_chapters_carry_their_state_and_start() {
        use teyvatme_protocol::Record;
        let mut data = PlayerData::new(
            TestGameData {
                id_tables: r#""tribal_chapters": [1, 2, 3, 4]"#,
                ..Default::default()
            }
            .build(),
        );
        let chapter = |id: u64, state: u64, started: Option<u64>| Record {
            varints: match started {
                Some(at) => BTreeMap::from([(3, id), (7, state), (11, at)]),
                None => BTreeMap::from([(3, id), (7, state)]),
            },
            ..Default::default()
        };
        let list = |records: Vec<Record>| RecordsMessage {
            records,
            ..Default::default()
        };
        let chapters = list(vec![
            chapter(1, 4, Some(1_730_000_000)),
            chapter(2, 4, Some(1_760_000_000)),
            chapter(3, 2, None),
        ]);
        assert_eq!(data.apply_tribal_chapters(&chapters), Some(3));
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(
            json["gi_exploration"]["tribalChapters"],
            serde_json::json!({
                "1": {"state": "finished", "startedAt": 1_730_000_000},
                "2": {"state": "finished", "startedAt": 1_760_000_000},
                "3": {"state": "locked"},
            })
        );
        // An id the table lacks, a repeat, a state past 4, or too few: another
        // message.
        for other in [
            list(vec![
                chapter(1, 4, None),
                chapter(2, 4, None),
                chapter(9, 2, None),
            ]),
            list(vec![
                chapter(1, 4, None),
                chapter(1, 4, None),
                chapter(2, 2, None),
            ]),
            list(vec![
                chapter(1, 5, None),
                chapter(2, 5, None),
                chapter(3, 2, None),
            ]),
            list(vec![chapter(1, 4, None)]),
        ] {
            assert_eq!(data.apply_tribal_chapters(&other), None);
        }
    }

    #[test]
    fn the_profile_card_is_the_accounts_own() {
        use teyvatme_protocol::{ProfilePicture, SocialProfile};
        let mut data = player_data();
        // The account UID is the item guids' top half.
        let mora = || material_item(104003, minted_guid(812_345_678, 1), 12);
        data.process_items(&[mora()]);
        let card = |uid: u32, texts: &[&str]| SocialProfile {
            uid,
            texts: texts.iter().map(|t| t.to_string()).collect(),
            name_card: Some(210_001),
            picture: Some(ProfilePicture {
                id: Some(1001),
                frame_id: Some(100_016),
                ..Default::default()
            }),
            birthday: Some((1, 2)),
        };
        let player = |data: &PlayerData| {
            serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap()["gi_player"].clone()
        };
        data.set_nickname("player01".to_string());
        // Another player's card (opened from the friend list) is not ours.
        data.process_profile(card(811_111_111, &["player02", "Hi"]));
        assert_eq!(player(&data)["nickname"], "player01");
        assert!(player(&data).get("nameCard").is_none());
        // Ours: the text that isn't the nickname is the signature.
        data.process_profile(card(812_345_678, &["Hello", "player01"]));
        let ours = player(&data);
        assert_eq!(ours["signature"], "Hello");
        assert_eq!(ours["nameCard"], 210_001);
        assert_eq!(
            ours["profilePicture"],
            serde_json::json!({"id": 1001, "frameId": 100_016})
        );
        assert_eq!(ours["birthday"], serde_json::json!({"month": 1, "day": 2}));
        // Only the nickname on the card: no signature set.
        data.process_profile(card(812_345_678, &["player01"]));
        assert_eq!(player(&data)["signature"], "");
        // Other players' cards after it never push the account's own out.
        for other in 0..20 {
            data.process_profile(card(811_111_200 + other, &["player03"]));
        }
        assert_eq!(player(&data)["nameCard"], 210_001);
        assert_eq!(data.profiles.len(), MAX_PROFILES);
        // A new login forgets them.
        data.reset();
        data.process_items(&[mora()]);
        assert!(player(&data).get("nickname").is_none());
    }

    #[test]
    fn an_update_of_one_event_keeps_the_others() {
        use teyvatme_protocol::EventInfo;
        let mut data = player_data();
        let event = |end: u32| EventInfo {
            schedule: 1,
            start: 1_790_000_000,
            end,
            watchers: BTreeMap::new(),
        };
        let ids = |data: &PlayerData| -> Vec<u32> {
            data.collections
                .events
                .as_ref()
                .unwrap()
                .keys()
                .copied()
                .collect()
        };
        // The login's list.
        data.process_collection(collections::CollectionPart::Events(BTreeMap::from([
            (5001, event(1_791_000_000)),
            (5002, event(1_791_000_000)),
            (5003, event(1_791_000_000)),
        ])));
        // In play the game sends one event as it moves on, alone.
        data.process_collection(collections::CollectionPart::Events(BTreeMap::from([(
            5002,
            event(1_792_000_000),
        )])));
        assert_eq!(ids(&data), vec![5001, 5002, 5003]);
        assert_eq!(
            data.collections.events.as_ref().unwrap()[&5002].end,
            1_792_000_000
        );
        // A new login starts its list over.
        data.reset();
        data.process_collection(collections::CollectionPart::Events(BTreeMap::from([(
            5004,
            event(1_791_000_000),
        )])));
        assert_eq!(ids(&data), vec![5004]);
    }

    #[test]
    fn the_wardrobe_says_who_wears_what() {
        use teyvatme_protocol::{AvatarWardrobe, SavedTeam, WeaponSkin};
        let mut data = PlayerData::new(
            TestGameData {
                character_map: r#""10000046": "Hu Tao", "10000005": "Traveler", "10000007": "Traveler""#,
                ..Default::default()
            }
            .build(),
        );
        let guid = |n: u64| (812_345_678u64 << 32) + n;
        let mut hu_tao = avatar(10000046, &[]);
        hu_tao.guid = guid(1);
        hu_tao.costume_id = 204_601;
        hu_tao.wearing_flycloak_id = 140_002;
        let mut traveler = avatar(10000005, &[]);
        traveler.guid = guid(2);
        traveler.wearing_flycloak_id = 140_001;
        traveler.trace_effect_id = 215_001;
        // The other body wears the default glider and sits in no team: the
        // body in a team speaks for "Traveler", whatever order the roster's
        // map yields them in.
        let mut twin = avatar(10000007, &[]);
        twin.guid = guid(3);
        twin.wearing_flycloak_id = 140_002;
        data.process_characters(&[twin.clone(), hu_tao, traveler, twin]);
        data.process_collection(CollectionPart::Wardrobe(AvatarWardrobe {
            gliders: vec![140_001, 140_002],
            outfits: vec![204_601],
            trails: vec![215_001],
            teams: BTreeMap::from([(
                5,
                SavedTeam {
                    name: "Vape".to_string(),
                    avatar_guids: vec![guid(1), guid(2), guid(9)],
                },
            )]),
            current_team: Some(5),
        }));
        data.process_collection(CollectionPart::WeaponSkins(vec![
            WeaponSkin {
                id: 310_001,
                worn_by: vec![guid(1)],
                expires: None,
            },
            WeaponSkin {
                id: 390_001,
                worn_by: vec![],
                expires: Some(1_794_362_399),
            },
        ]));
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(
            json["gi_wardrobe"],
            serde_json::json!({
                "outfits": {"owned": [204_601], "worn": {"HuTao": 204_601}},
                "gliders": {"owned": [140_001, 140_002], "worn": {"HuTao": 140_002, "Traveler": 140_001}},
                "weaponSkins": {"owned": [310_001, 390_001], "worn": {"HuTao": 310_001}, "expires": {"390001": 1_794_362_399}},
                "trails": {"owned": [215_001], "worn": {"Traveler": 215_001}},
                // A guid the roster doesn't hold is left out of its team.
                "teams": {"5": {"name": "Vape", "characters": ["HuTao", "Traveler"]}},
                "currentTeam": 5,
            })
        );
        // A later message of a few characters has no wardrobe: what is held
        // stays.
        data.process_collection(CollectionPart::Wardrobe(AvatarWardrobe::default()));
        let later = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(later["gi_wardrobe"], json["gi_wardrobe"]);
        data.reset();
        assert!(data.is_empty());
    }

    // -- gi_endgame -------------------------------------------------------------------

    const ENDGAME_DATA: &str = r#"
        "theater_seasons": {
            "31": {"begin": "2026-11-01 04:00:00", "difficulties": [125, 126, 127, 128, 129]},
            "32": {"begin": "2026-12-01 04:00:00", "difficulties": [130, 131, 132, 133, 134]}
        },
        "theater_difficulties": {
            "125": {"level": 1, "acts": 3}, "126": {"level": 2, "acts": 6},
            "127": {"level": 3, "acts": 8}, "128": {"level": 4, "acts": 10},
            "129": {"level": 5, "acts": 10, "extras": 2},
            "130": {"level": 1, "acts": 3}, "134": {"level": 5, "acts": 10, "extras": 2}
        },
        "stygian_seasons": [5269012, 5269013]"#;

    fn endgame_data() -> PlayerData {
        PlayerData::new(
            TestGameData {
                character_map: r#""10000046": "Hu Tao", "10000005": "Traveler""#,
                material_map: r#""104002": "Adventurer's Experience""#,
                endgame: ENDGAME_DATA,
                ..Default::default()
            }
            .build(),
        )
    }

    #[test]
    fn the_endgame_attach_follows_the_sharing_switches() {
        use teyvatme_protocol::TheaterDetail;

        use crate::sharing::{Part, PartsOff, Sharing};
        let mut data = endgame_data();
        // A UID, as read from the items' guids.
        data.process_items(&[material_item(104002, minted_guid(812_345_678, 7), 12)]);
        assert!(data.apply_theater(&TheaterDetail {
            start: 1_793_476_800,
            end: 1_796_068_799,
            arcana: None,
            small: vec![31, 8, 19, 2, 7, 127, 8, 1, 8, 1],
            lists: vec![vec![1, 2, 3], vec![1, 2], vec![3, 6], vec![1, 2, 3]],
        }));
        let share = |off: &[Part], routes_by_uid: bool| {
            let mut parts = PartsOff::default();
            for part in off {
                parts.set_shared(*part, false);
            }
            Sharing {
                off: parts,
                routes_by_uid,
            }
        };
        assert!(data.gi_endgame().is_some());
        assert!(data.attach_uid().is_some());
        // Endgame not shared: nothing for an attach to carry.
        data.set_sharing(share(&[Part::Endgame], true));
        assert!(data.gi_endgame().is_none());
        // The account numbers not shared: the UID still names the attach
        // while uploads go by UID, and stays home to one chosen account.
        data.set_sharing(share(&[Part::Numbers], true));
        assert!(data.gi_endgame().is_some() && data.attach_uid().is_some());
        data.set_sharing(share(&[Part::Numbers], false));
        assert!(data.attach_uid().is_none());
    }

    #[test]
    fn an_export_made_before_an_endgame_change_does_not_hold_it() {
        use teyvatme_protocol::TheaterDetail;

        let mut data = endgame_data();
        data.process_items(&[material_item(104002, minted_guid(812_345_678, 7), 12)]);
        // As the upload button sends it: JSON made earlier, read back.
        let made_now = |data: &PlayerData| -> good::Good {
            let (good, _) = data.export_at(&ExportSettings::default(), 0);
            serde_json::from_str(&serde_json::to_string(&good).unwrap()).unwrap()
        };
        let before = made_now(&data);
        assert!(data.holds_endgame_of(&before), "nothing changed");
        assert!(data.apply_theater(&TheaterDetail {
            start: 1_793_476_800,
            end: 1_796_068_799,
            arcana: None,
            small: vec![31, 8, 19, 2, 7, 127, 8, 1, 8, 1],
            lists: vec![vec![1, 2, 3], vec![1, 2], vec![3, 6], vec![1, 2, 3]],
        }));
        assert!(!data.holds_endgame_of(&before), "made before the change");
        let after = made_now(&data);
        assert!(after.gi_endgame.is_some());
        assert!(data.holds_endgame_of(&after), "read back equal");
    }

    #[test]
    fn the_theater_stars_are_read_when_the_starred_acts_can_be_told() {
        use teyvatme_protocol::TheaterDetail;
        let mut data = endgame_data();
        let theater = |data: &PlayerData| {
            serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap()
                ["gi_endgame"]["theater"]
                .clone()
        };
        // Hard Mode (8 acts, no extra bouts), act 5 without its star: the
        // acts cleared, the starred acts, the reward acts and three
        // difficulty levels are the lists; the count 7 is among the numbers
        // (so are the act count three times over, and a counter at 2).
        let hard = TheaterDetail {
            start: 1_793_476_800,
            end: 1_796_068_799,
            arcana: None,
            small: vec![31, 8, 19, 2, 7, 127, 8, 1, 8, 1],
            lists: vec![
                vec![1, 2, 3, 4, 5, 6, 7, 8],
                vec![1, 2, 3, 4, 6, 7, 8],
                vec![3, 6],
                vec![1, 2, 3],
            ],
        };
        assert!(data.apply_theater(&hard));
        assert_eq!(
            theater(&data),
            serde_json::json!({
                "season": 31, "difficulty": 127, "level": 3, "acts": 8,
                "stars": 7, "maxStars": 8, "starredActs": [1, 2, 3, 4, 6, 7, 8]
            })
        );
        // Lunar Mode (10 acts and 2 extra bouts), every star: both act
        // lists are the acts, both bout lists the bouts, and 12 is among
        // the numbers.
        let lunar = TheaterDetail {
            start: 1_793_476_800,
            end: 1_796_068_799,
            arcana: None,
            small: vec![31, 10, 25, 3, 12, 5, 129, 2, 10, 1, 10, 1, 2],
            lists: vec![
                vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
                vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
                vec![1, 2],
                vec![1, 2],
                vec![3, 6, 9, 12],
                vec![3, 4, 5],
                vec![21],
            ],
        };
        assert!(data.apply_theater(&lunar));
        assert_eq!(theater(&data)["stars"], 12);
        assert_eq!(theater(&data)["maxStars"], 12);
        assert_eq!(
            theater(&data)["starredActs"],
            serde_json::json!((1..=10).collect::<Vec<_>>())
        );
        // One extra bout starred of the two: 11.
        let one_bout = TheaterDetail {
            small: vec![31, 10, 11, 129],
            lists: vec![
                vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
                vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
                vec![1, 2],
                vec![1],
            ],
            ..lunar.clone()
        };
        assert!(data.apply_theater(&one_bout));
        assert_eq!(theater(&data)["stars"], 11);

        // Left out: fewer than four acts cleared (the short lists cannot be
        // told apart), two different starred-looking lists, or a count the
        // numbers do not carry.
        for (small, lists) in [
            (
                vec![31, 3, 127, 3],
                vec![vec![1, 2, 3], vec![1, 2], vec![1, 2, 3]],
            ),
            (
                vec![31, 8, 127, 7, 6],
                vec![
                    vec![1, 2, 3, 4, 5, 6, 7, 8],
                    vec![1, 2, 3, 4, 6, 7, 8],
                    vec![1, 2, 3, 4, 5, 6],
                ],
            ),
            (
                vec![31, 8, 127],
                vec![vec![1, 2, 3, 4, 5, 6, 7, 8], vec![1, 2, 3, 4, 6, 7, 8]],
            ),
        ] {
            let detail = TheaterDetail {
                small,
                lists,
                ..hard.clone()
            };
            assert!(data.apply_theater(&detail));
            let json = theater(&data);
            assert!(json.get("stars").is_none(), "{json}");
            assert!(json.get("starredActs").is_none(), "{json}");
            assert_eq!(json["maxStars"], 8);
        }
    }

    #[test]
    fn the_theater_season_is_the_one_opening_at_the_window_start() {
        use teyvatme_protocol::TheaterDetail;
        let mut data = endgame_data();
        // Asia: 2026-11-01 04:00 UTC+8.
        let detail = TheaterDetail {
            start: 1_793_476_800,
            end: 1_796_068_799,
            arcana: None,
            small: vec![10, 25, 31, 2, 129],
            lists: vec![vec![1, 2, 3, 4, 5, 6, 7], vec![1, 2], vec![3, 6, 9, 12]],
        };
        let detail = TheaterDetail {
            arcana: Some(BTreeMap::from([(2, 1), (7, 2), (22, 1)])),
            ..detail
        };
        assert!(data.apply_theater(&detail));
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(
            json["gi_endgame"],
            serde_json::json!({"theater": {
                "season": 31, "difficulty": 129, "level": 5, "acts": 7, "maxStars": 12,
                "arcana": {"2": 1, "7": 2, "22": 1}
            }})
        );

        // America (UTC-5) opens the same season 13 hours later; no difficulty
        // chosen yet and no acts: a season not entered.
        let detail = TheaterDetail {
            start: 1_793_476_800 + 13 * 3600,
            end: 1_796_068_799 + 13 * 3600,
            arcana: None,
            small: vec![24, 10, 31, 2],
            lists: vec![],
        };
        assert!(data.apply_theater(&detail));
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(
            json["gi_endgame"]["theater"],
            serde_json::json!({"season": 31, "acts": 0})
        );

        // A window the data has no season for, or one that does not name its
        // season, changes nothing.
        let stranger = TheaterDetail {
            start: 1_793_476_800 - 86_400 * 31,
            end: 1_793_476_799,
            arcana: None,
            small: vec![30, 129],
            lists: vec![],
        };
        assert!(!data.apply_theater(&stranger));
        let unnamed = TheaterDetail {
            start: 1_793_476_800,
            end: 1_796_068_799,
            arcana: None,
            small: vec![10, 129],
            lists: vec![],
        };
        assert!(!data.apply_theater(&unnamed));
        data.reset();
        assert!(data.export_endgame().is_none());
    }

    #[test]
    fn stygian_records_keep_known_seasons_and_the_accounts_own_team() {
        use teyvatme_protocol::{
            Figure, StygianFight, StygianMember, StygianPlayer, StygianRecord, StygianTeam,
        };
        let mut data = endgame_data();
        let uid = 812_345_678u64;
        let guid = |n: u64| (uid << 32) + n;
        let mut hu_tao = avatar(10000046, &[]);
        hu_tao.guid = guid(1);
        data.process_characters(&[hu_tao]);
        data.process_items(&[material_item(104_002, guid(2), 3)]);
        assert_eq!(data.account_uid(), Some(uid as u32));

        let record = |schedule: u32, teams: Vec<StygianTeam>| StygianRecord {
            schedule,
            difficulty: 6,
            at_ms: 1_790_972_494_088,
            players: teams
                .iter()
                .enumerate()
                .map(|(i, t)| StygianPlayer {
                    uid: t.uid,
                    index: i as u32 + 1,
                    nickname: (teams.len() > 1).then(|| format!("Player{}", i + 1)),
                    picture: Some(1001 + i as u32),
                    ..Default::default()
                })
                .collect(),
            fights: vec![
                StygianFight {
                    time: 51,
                    finished: true,
                    teams: teams.clone(),
                    strike: Some(Figure {
                        value: 367_183,
                        by: Some(10000046),
                    }),
                    damage: Some(Figure {
                        value: 15_616_746,
                        by: None,
                    }),
                },
                StygianFight {
                    time: 0,
                    finished: false,
                    teams,
                    ..Default::default()
                },
            ],
        };
        let member = |id: u32, level: u32, constellation: Option<u32>| StygianMember {
            id,
            level: Some(level),
            constellation,
            ..Default::default()
        };
        let mine = StygianTeam {
            uid,
            avatars: vec![10000046, 10000005, 10000999],
            members: vec![
                member(10000046, 90, Some(1)),
                member(10000005, 80, Some(6)),
                // Not in the game data: left out like in `team`.
                member(10000999, 90, Some(0)),
            ],
        };
        let friend = StygianTeam {
            uid: 823_456_789,
            avatars: vec![10000005],
            members: vec![member(10000005, 100, None)],
        };
        let records = vec![
            record(5_269_012, vec![mine.clone()]),
            record(5_269_012, vec![friend.clone(), mine.clone()]),
            // A season the data does not know: dropped.
            record(5_269_099, vec![mine]),
        ];
        assert_eq!(data.apply_stygian_records(&records), 2);
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        let solo_team = serde_json::json!([{"p": 1, "team": [
            {"key": "HuTao", "level": 90, "constellation": 1},
            {"key": "Traveler", "level": 80, "constellation": 6}
        ]}]);
        // The friend is 1P, the account 2P: listed by position.
        let coop_teams = serde_json::json!([
            {"p": 1, "team": [{"key": "Traveler", "level": 100}]},
            {"p": 2, "team": [
                {"key": "HuTao", "level": 90, "constellation": 1},
                {"key": "Traveler", "level": 80, "constellation": 6}
            ]}
        ]);
        assert_eq!(
            json["gi_endgame"]["stygian"],
            serde_json::json!({"records": [
                {"season": 5269012, "difficulty": 6, "at": 1790972494, "coop": false, "fights": [
                    {"time": 51, "done": true, "team": ["HuTao", "Traveler"],
                     "strike": {"value": 367183, "by": "HuTao"}, "damage": {"value": 15616746},
                     "players": solo_team},
                    {"time": 0, "done": false, "team": ["HuTao", "Traveler"], "players": solo_team}
                ]},
                {"season": 5269012, "difficulty": 6, "at": 1790972494, "coop": true, "fights": [
                    {"time": 51, "done": true, "team": ["HuTao", "Traveler"],
                     "strike": {"value": 367183, "by": "HuTao"}, "damage": {"value": 15616746},
                     "players": coop_teams},
                    {"time": 0, "done": false, "team": ["HuTao", "Traveler"], "players": coop_teams}
                ], "players": [
                    {"p": 1, "self": false, "picture": 1001, "nickname": "Player1"},
                    {"p": 2, "self": true, "picture": 1002, "nickname": "Player2"}
                ]}
            ]})
        );
        assert!(
            !json["gi_endgame"]["stygian"]
                .to_string()
                .contains("823456789")
        );
        // Without an account (no inventory), nothing is believed.
        let mut fresh = endgame_data();
        assert_eq!(fresh.apply_stygian_records(&records), 0);

        // The decoder stamps the change for a snapshot once: a re-send of
        // the same records (the screen opened again) is a no-op, a new set
        // counts again.
        use teyvatme_protocol::CommandMatch;

        use crate::decode::{AppliedData, apply_commands};
        let version = data.endgame_version();
        let applied = apply_commands(
            &mut data,
            vec![(1, CommandMatch::StygianRecords(records.clone()))],
        );
        assert_eq!(
            applied,
            AppliedData {
                routine: true,
                ..AppliedData::default()
            }
        );
        assert_eq!(data.endgame_version(), version);
        let mut solo = records[0].clone();
        solo.fights[1].finished = true;
        let applied = apply_commands(
            &mut data,
            vec![(1, CommandMatch::StygianRecords(vec![solo]))],
        );
        assert_eq!(
            applied,
            AppliedData {
                routine: true,
                endgame: true,
                ..AppliedData::default()
            }
        );
        assert_eq!(data.endgame_version(), version + 1);
    }

    #[test]
    fn the_abyss_record_book_is_labelled_and_exported() {
        use teyvatme_protocol::AbyssRecord;
        let mut data = endgame_data();
        let record = |schedule: u32, figures: &[(u32, (u32, u64))]| AbyssRecord {
            schedule,
            floor: 12,
            chamber: 3,
            stars: 36,
            figures: figures.iter().copied().collect(),
            picked: vec![(10000046, 17), (10000005, 17), (10000999, 17)],
        };
        let book = vec![
            record(
                123,
                &[
                    (1, (10000005, 24)),
                    (6, (10000046, 17_911)),
                    (10, (10000046, 6_424_192)),
                    (11, (10000046, 111)),
                    (12, (10000999, 85)),
                ],
            ),
            record(122, &[(1, (10000005, 13)), (10, (10000046, 5_800_611))]),
        ];
        assert_eq!(data.apply_abyss_records(&book), 2);
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        // Oldest first; a character the data lacks has no key (its figure
        // keeps the value); the empty figure is absent.
        assert_eq!(
            json["gi_endgame"]["abyss"],
            serde_json::json!({ "periods": [
                {
                    "season": 122, "floor": 12, "chamber": 3, "stars": 36,
                    "strike": { "value": 5800611, "by": "HuTao" },
                    "bursts": { "value": 13, "by": "Traveler" },
                    "picked": [{ "key": "HuTao", "times": 17 }, { "key": "Traveler", "times": 17 }]
                },
                {
                    "season": 123, "floor": 12, "chamber": 3, "stars": 36,
                    "defeats": { "value": 111, "by": "HuTao" },
                    "strike": { "value": 6424192, "by": "HuTao" },
                    "damageTaken": { "value": 17911, "by": "HuTao" },
                    "skills": { "value": 85 },
                    "bursts": { "value": 24, "by": "Traveler" },
                    "picked": [{ "key": "HuTao", "times": 17 }, { "key": "Traveler", "times": 17 }]
                }
            ] })
        );
        // The same book again changes nothing; a reshuffled layout keeps the
        // periods but no figures.
        let version = data.endgame_version();
        assert_eq!(data.apply_abyss_records(&book), 2);
        assert_eq!(data.endgame_version(), version);
        let reshuffled = vec![record(
            123,
            &[(3, (10000046, 111)), (10, (10000046, 6_424_192))],
        )];
        assert_eq!(data.apply_abyss_records(&reshuffled), 1);
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert_eq!(
            json["gi_endgame"]["abyss"]["periods"][0],
            serde_json::json!({
                "season": 123, "floor": 12, "chamber": 3, "stars": 36,
                "picked": [{ "key": "HuTao", "times": 17 }, { "key": "Traveler", "times": 17 }]
            })
        );
        assert_eq!(data.endgame_version(), version + 1);
    }

    #[test]
    fn teams_follow_the_party_setup() {
        use teyvatme_protocol::{AvatarWardrobe, SavedTeam};
        let mut data = PlayerData::new(
            TestGameData {
                character_map: r#""10000046": "Hu Tao", "10000005": "Traveler""#,
                ..Default::default()
            }
            .build(),
        );
        let guid = |n: u64| (812_345_678u64 << 32) + n;
        let team = |name: &str, guids: &[u64]| SavedTeam {
            name: name.to_string(),
            avatar_guids: guids.to_vec(),
        };
        let mut hu_tao = avatar(10000046, &[]);
        hu_tao.guid = guid(1);
        let mut traveler = avatar(10000005, &[]);
        traveler.guid = guid(2);
        data.process_characters(&[hu_tao, traveler]);
        // Nothing before the login's wardrobe.
        let edit = BTreeMap::from([(3, team("", &[guid(2)]))]);
        assert_eq!(data.apply_team_update(&edit), 0);
        assert_eq!(data.apply_party(&[vec![guid(2), guid(102)]]), None);
        data.process_collection(CollectionPart::Wardrobe(AvatarWardrobe {
            teams: BTreeMap::from([
                (1, team("Vape", &[guid(1), guid(2)])),
                (2, team("", &[guid(1)])),
            ]),
            current_team: Some(1),
            ..Default::default()
        }));
        let teams = |data: &PlayerData| {
            let json =
                serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
            (
                json["gi_wardrobe"]["teams"].clone(),
                json["gi_wardrobe"]["currentTeam"].clone(),
            )
        };

        // A new team, and an edit; again is no change.
        assert_eq!(data.apply_team_update(&edit), 1);
        let edit = BTreeMap::from([(1, team("Vape", &[guid(2), guid(1)]))]);
        assert_eq!(data.apply_team_update(&edit), 1);
        assert_eq!(data.apply_team_update(&edit), 0);
        // A guid that is no held character: not the team message.
        let stranger = BTreeMap::from([(2, team("", &[guid(1), guid(9)]))]);
        assert_eq!(data.apply_team_update(&stranger), 0);
        assert_eq!(
            teams(&data).0,
            serde_json::json!({
                "1": {"name": "Vape", "characters": ["Traveler", "HuTao"]},
                "2": {"name": "", "characters": ["HuTao"]},
                "3": {"name": "", "characters": ["Traveler"]},
            })
        );

        // The party names the team, guids beside (weapons) or not.
        assert_eq!(data.apply_party(&[vec![guid(1), guid(101)]]), Some(2));
        assert_eq!(data.apply_party(&[vec![guid(1), guid(101)]]), None);
        assert_eq!(teams(&data).1, serde_json::json!(2));
        // Out of order, someone else's character beside, or a trial
        // character: no saved team.
        assert_eq!(data.apply_party(&[vec![guid(1)], vec![guid(2)]]), None);
        assert_eq!(
            data.apply_party(&[vec![guid(2)], vec![guid(1)], vec![guid(50)]]),
            None
        );
        assert_eq!(data.apply_party(&[vec![guid(2)], vec![guid(1)]]), Some(1));
        // Two teams alike: which one is in use is unknown.
        data.apply_team_update(&BTreeMap::from([(4, team("", &[guid(2)]))]));
        assert_eq!(data.apply_party(&[vec![guid(2)]]), None);
        assert_eq!(teams(&data).1, serde_json::json!(1));
    }

    // -- gi_anecdotes ----------------------------------------------------------------

    fn book() -> AnecdoteData {
        let entry = |id: u32, state: u32, finish_count: u32| teyvatme_protocol::Anecdote {
            id,
            state,
            finish_count,
        };
        AnecdoteData {
            anecdotes: vec![
                entry(100_001, 3, 1),
                entry(101_604, 0, 2),
                entry(107_302, 2, 0),
            ],
            unlocked_areas: vec![3, 1, 2],
            reward: Some(teyvatme_protocol::AnecdoteReward {
                index: 12,
                progress: 4,
                target: 10,
            }),
            wish: Some(teyvatme_protocol::AnecdoteWish {
                npc_id: Some(9801),
                last_wish_time: 1_790_000_000,
            }),
        }
    }

    #[test]
    fn the_book_is_exported_as_the_contract_writes_it() {
        let mut data = player_data();
        data.process_anecdotes(&book());

        let good = data.export_at(&settings(), NOW_SECS * 1000).0;
        let json = serde_json::to_value(&good).unwrap();
        assert_eq!(
            json["gi_anecdotes"],
            serde_json::json!({
                "anecdotes": {
                    "100001": { "state": 3, "finishCount": 1 },
                    "101604": { "state": 0, "finishCount": 2 },
                    "107302": { "state": 2, "finishCount": 0 },
                },
                "unlockedAreas": [1, 2, 3],
                "reward": { "index": 12, "progress": 4, "target": 10 },
                "wish": { "npcId": 9801, "lastWishTime": 1_790_000_000 },
            })
        );
    }

    #[test]
    fn recorded_anecdotes_count_finished_or_recorded_entries() {
        let mut data = player_data();
        assert_eq!(data.recorded_anecdotes(), None);
        data.process_anecdotes(&book());
        // 100001 (state 3) and 101604 (finished twice); 107302 is in progress.
        assert_eq!(data.recorded_anecdotes(), Some(2));
    }

    #[test]
    fn no_book_captured_means_no_gi_anecdotes_key() {
        let mut data = player_data();
        data.process_properties(&login_properties());
        let json = serde_json::to_value(data.export_at(&settings(), NOW_SECS * 1000).0).unwrap();
        assert!(json.as_object().unwrap().get("gi_anecdotes").is_none());
    }

    #[test]
    fn a_newer_book_replaces_the_old_one() {
        let mut data = player_data();
        data.process_anecdotes(&book());
        let mut newer = book();
        newer.anecdotes.truncate(1);
        newer.reward = None;
        newer.wish = None;
        data.process_anecdotes(&newer);

        let exported = data.export_anecdotes(NOW_SECS).unwrap();
        assert_eq!(
            exported.anecdotes.keys().copied().collect::<Vec<_>>(),
            [100_001]
        );
        assert_eq!(exported.reward, None);
        assert_eq!(exported.wish, None);
    }

    #[test]
    fn reset_forgets_the_book() {
        let mut data = player_data();
        data.process_anecdotes(&book());
        assert!(!data.is_empty());
        data.reset();
        assert!(data.is_empty());
        assert_eq!(data.export_anecdotes(NOW_SECS), None);
    }

    #[test]
    fn an_implausible_wish_time_leaves_out_only_the_wish() {
        let mut data = player_data();
        let mut stale = book();
        stale.wish = Some(teyvatme_protocol::AnecdoteWish {
            npc_id: None,
            last_wish_time: (NOW_SECS + CLOCK_SLACK_SECS + 1) as u32,
        });
        data.process_anecdotes(&stale);

        let exported = data.export_anecdotes(NOW_SECS).unwrap();
        assert_eq!(exported.wish, None);
        assert_eq!(exported.anecdotes.len(), 3);
    }

    #[test]
    fn a_book_with_values_outside_the_contract_is_not_exported() {
        let mut data = player_data();
        let mut bad = book();
        bad.anecdotes[0].state = MAX_ANECDOTE_STATE + 1;
        data.process_anecdotes(&bad);
        assert_eq!(data.export_anecdotes(NOW_SECS), None);
    }

    // -- gi_achievement_times ------------------------------------------------------

    /// 2026-10-05 00:00:00 UTC, standing in for "now".
    const NOW_SECS: u64 = 1_791_158_400;

    fn achievement(id: u32, status: u32, finish_timestamp: Option<u32>) -> Achievement {
        Achievement {
            progress: None,
            id,
            status,
            finish_timestamp,
        }
    }

    #[test]
    fn finish_times_are_exported_for_completed_achievements() {
        let mut data = player_data();
        data.process_achievements(&[
            achievement(80001, 2, Some(1_650_000_000)), // finished
            achievement(80002, 3, Some(1_700_000_000)), // reward taken
            achievement(80003, 1, Some(1_700_000_000)), // unfinished: not done
            achievement(80004, 3, None),                // done, time not recorded
        ]);

        assert_eq!(
            data.export_achievement_times(NOW_SECS),
            BTreeMap::from([(80001, 1_650_000_000), (80002, 1_700_000_000)])
        );
    }

    #[test]
    fn achievement_updates_move_held_achievements_forward() {
        let mut data = player_data();
        data.process_achievements(&[
            Achievement {
                progress: Some((2, 5)),
                ..achievement(80001, 1, None)
            },
            achievement(80002, 3, Some(1_700_000_000)),
        ]);
        // Finished: the update carries no progress, so the held one stays.
        let finished = achievement(80001, 2, Some(1_790_000_000));
        assert_eq!(
            data.apply_achievement_updates(std::slice::from_ref(&finished)),
            1
        );
        assert_eq!(
            data.achievements[&80001],
            Achievement {
                progress: Some((2, 5)),
                ..finished
            }
        );
        assert_eq!(
            data.export_achievement_times(NOW_SECS).get(&80001),
            Some(&1_790_000_000)
        );
        // The game's re-send of an unchanged one changes nothing.
        assert_eq!(
            data.apply_achievement_updates(&[achievement(80002, 3, Some(1_700_000_000))]),
            0
        );
    }

    #[test]
    fn a_progress_pair_the_full_list_lacked_is_kept_but_is_no_change() {
        let mut data = player_data();
        data.process_achievements(&[
            achievement(80001, 3, Some(1_700_000_000)),
            Achievement {
                progress: Some((3, 10)),
                ..achievement(80002, 1, None)
            },
        ]);
        // The game's re-send of a long-finished one, now with `1/1`: kept,
        // not counted (the export would be rebuilt for nothing).
        let resent = Achievement {
            progress: Some((1, 1)),
            ..achievement(80001, 3, Some(1_700_000_000))
        };
        assert_eq!(
            data.apply_achievement_updates(std::slice::from_ref(&resent)),
            0
        );
        assert_eq!(data.achievements[&80001], resent);
        assert_eq!(data.apply_achievement_updates(&[resent]), 0);
        // A finished one's count running on: kept, not counted.
        let ran_on = Achievement {
            progress: Some((7, 1)),
            ..achievement(80001, 3, Some(1_700_000_000))
        };
        assert_eq!(
            data.apply_achievement_updates(std::slice::from_ref(&ran_on)),
            0
        );
        assert_eq!(data.achievements[&80001], ran_on);
        // Real progress counts.
        let progressed = Achievement {
            progress: Some((4, 10)),
            ..achievement(80002, 1, None)
        };
        assert_eq!(data.apply_achievement_updates(&[progressed]), 1);
        assert_eq!(data.achievements[&80002].progress, Some((4, 10)));
        // So do a finish and a claim.
        assert_eq!(
            data.apply_achievement_updates(&[achievement(80002, 2, Some(1_794_094_240))]),
            1
        );
        assert_eq!(
            data.apply_achievement_updates(&[achievement(80002, 3, Some(1_794_094_240))]),
            1
        );
    }

    #[test]
    fn achievement_updates_that_go_back_or_name_unheld_ids_are_ignored() {
        let mut data = player_data();
        data.process_achievements(&[
            achievement(80001, 3, Some(1_700_000_000)),
            achievement(80002, 1, None),
        ]);
        let before = data.achievements.clone();
        // A lower status, a lost finish time, an id the list never had.
        for updates in [
            vec![achievement(80001, 1, None)],
            vec![achievement(80001, 3, None)],
            vec![
                achievement(80002, 2, Some(1_790_000_000)),
                achievement(80999, 2, None),
            ],
            vec![],
        ] {
            assert_eq!(data.apply_achievement_updates(&updates), 0);
        }
        assert_eq!(data.achievements, before);
    }

    #[test]
    fn implausible_finish_times_are_left_out() {
        let tomorrow = (NOW_SECS + CLOCK_SLACK_SECS) as u32;
        let mut data = player_data();
        data.process_achievements(&[
            achievement(80001, 3, Some(1_600_127_999)), // before 2020-09-15
            achievement(80002, 3, Some(1_600_128_000)), // 2020-09-15: the edge
            achievement(80003, 3, Some(tomorrow)),      // a day ahead: the edge
            achievement(80004, 3, Some(tomorrow + 1)),  // further ahead
            achievement(80005, 3, Some(5)),             // a counter, not a time
        ]);

        assert_eq!(
            data.export_achievement_times(NOW_SECS),
            BTreeMap::from([(80002, 1_600_128_000), (80003, tomorrow)])
        );
    }

    #[test]
    fn finish_times_never_name_an_achievement_the_list_leaves_out() {
        let mut data = player_data();
        data.process_achievements(&[
            achievement(80001, 3, Some(1_650_000_000)),
            achievement(80002, 1, Some(1_650_000_000)),
            achievement(80003, 0, Some(1_650_000_000)),
            achievement(80004, 2, None),
        ]);

        let listed: HashSet<u32> = data.export_achievements().unwrap().into_iter().collect();
        let timed = data.export_achievement_times(NOW_SECS);
        assert!(timed.keys().all(|id| listed.contains(id)), "{timed:?}");
        assert_eq!(listed, HashSet::from([80001, 80004]));
    }

    #[test]
    fn no_finish_times_means_no_key() {
        let mut data = player_data();
        data.process_achievements(&[achievement(80001, 3, None)]);

        let mut report = ExportReport::default();
        let good = data.build_good(&settings(), &mut report, NOW_SECS * 1000);
        assert_eq!(good.gi_achievements, Some(vec![80001]));
        assert_eq!(good.gi_achievement_times, None);
    }

    // -- gi_characters ---------------------------------------------------------------

    /// A level 90 character with a friendship level and an obtained time as
    /// the 3.x field numbers carry them; 0 leaves a field unset.
    fn befriended(avatar_id: u32, friendship: u32, born_time: u32) -> AvatarInfo {
        let mut avatar = character(avatar_id, &[]);
        if friendship != 0 {
            avatar.fetter_info.mut_or_insert_default().exp_level = friendship;
        }
        avatar.born_time = born_time;
        avatar
    }

    fn roster_data() -> PlayerData {
        player_data_with(
            r#""10000002": "Kamisato Ayaka", "10000003": "Jean", "10000006": "Lisa",
               "10000046": "Hu Tao""#,
            "",
            "",
        )
    }

    fn character_extras(data: &PlayerData) -> Option<BTreeMap<String, good::GiCharacter>> {
        let mut report = ExportReport::default();
        data.build_good(&settings(), &mut report, NOW_SECS * 1000)
            .gi_characters
    }

    fn extra(friendship: Option<u32>, obtained_at: Option<u32>) -> good::GiCharacter {
        good::GiCharacter {
            friendship,
            obtained_at,
            // The test avatars' friendship EXP is 0.
            friendship_exp: friendship.map(|_| 0),
            ..Default::default()
        }
    }

    #[test]
    fn friendship_and_obtained_dates_are_exported_by_good_key() {
        let mut data = roster_data();
        data.process_characters(&[
            befriended(10000046, 10, 1_646_092_800),
            befriended(10000003, 7, 1_601_510_400),
        ]);

        assert_eq!(
            character_extras(&data),
            Some(BTreeMap::from([
                ("HuTao".to_string(), extra(Some(10), Some(1_646_092_800))),
                ("Jean".to_string(), extra(Some(7), Some(1_601_510_400))),
            ]))
        );
    }

    #[test]
    fn character_and_friendship_exp_are_exported_beside_their_levels() {
        let mut data = roster_data();
        let mut hutao = befriended(10000046, 9, 1_646_092_800);
        hutao.fetter_info.mut_or_insert_default().exp_number = 3_150;
        hutao
            .prop_map
            .insert(PROP_CHARACTER_EXP, prop_ival(120_000));
        // A misread EXP is left out, the rest of the character kept.
        let mut jean = befriended(10000003, 7, 1_601_510_400);
        jean.prop_map.insert(
            PROP_CHARACTER_EXP,
            prop_ival(i64::from(MAX_CHARACTER_EXP) + 1),
        );
        let mut lisa = befriended(10000006, 4, 1_601_510_400);
        lisa.prop_map.insert(PROP_CHARACTER_EXP, prop_ival(0));
        data.process_characters(&[hutao, jean, lisa]);

        let extras = character_extras(&data).unwrap();
        assert_eq!(extras["HuTao"].exp, Some(120_000));
        assert_eq!(extras["HuTao"].friendship_exp, Some(3_150));
        assert_eq!(extras["Jean"].exp, None);
        assert_eq!(extras["Jean"].friendship, Some(7));
        assert_eq!(extras["Lisa"].exp, Some(0));
    }

    #[test]
    fn an_implausible_value_is_left_out_of_its_character_only() {
        let mut data = roster_data();
        data.process_characters(&[
            befriended(10000046, 10, 1_646_092_800),
            befriended(10000003, 11, 1_601_510_400), // friendship above 10
            befriended(10000006, 4, 1_500_000_000),  // obtained before launch
            befriended(10000002, 0, 0),              // nothing recorded
        ]);

        assert_eq!(
            character_extras(&data),
            Some(BTreeMap::from([
                ("HuTao".to_string(), extra(Some(10), Some(1_646_092_800))),
                ("Jean".to_string(), extra(None, Some(1_601_510_400))),
                ("Lisa".to_string(), extra(Some(4), None)),
            ]))
        );
    }

    #[test]
    fn a_field_most_characters_fail_is_left_out_for_everyone() {
        // The obtained times look like small counters: the field number is
        // wrong for this version, so even the one value in range is dropped.
        let mut data = roster_data();
        data.process_characters(&[
            befriended(10000046, 10, 1_646_092_800),
            befriended(10000003, 7, 3),
            befriended(10000006, 4, 12),
        ]);

        assert_eq!(
            character_extras(&data),
            Some(BTreeMap::from([
                ("HuTao".to_string(), extra(Some(10), None)),
                ("Jean".to_string(), extra(Some(7), None)),
                ("Lisa".to_string(), extra(Some(4), None)),
            ]))
        );
    }

    #[test]
    fn half_the_roster_failing_does_not_distrust_a_field() {
        // A new account: the Traveler has no friendship level, and neither
        // does one other character yet.
        let mut data = roster_data();
        data.process_characters(&[
            befriended(10000046, 2, 1_646_092_800),
            befriended(10000003, 0, 1_601_510_400),
        ]);

        let extras = character_extras(&data).expect("both fields are trusted");
        assert_eq!(extras["HuTao"], extra(Some(2), Some(1_646_092_800)));
        assert_eq!(extras["Jean"], extra(None, Some(1_601_510_400)));
    }

    #[test]
    fn no_trusted_values_means_no_key() {
        let mut data = roster_data();
        data.process_characters(&[befriended(10000046, 0, 0), befriended(10000003, 0, 0)]);
        assert_eq!(character_extras(&data), None);
    }

    #[test]
    fn character_extras_follow_the_characters_the_export_holds() {
        let mut data = PlayerData::new(
            TestGameData {
                character_map: r#""10000046": "Hu Tao", "10000005": "Traveler""#,
                skill_type_map: r#""10067": "Burst""#,
                skill_element_map: r#""10067": "Anemo""#,
                ..Default::default()
            }
            .build(),
        );

        let mut traveler = befriended(10000005, 0, 1_601_510_400);
        traveler.skill_level_map.insert(10067, 1);
        let mut low_level = befriended(10000046, 10, 1_646_092_800);
        low_level.prop_map.insert(4001, prop_val(20));
        data.process_characters(&[traveler, low_level]);

        let mut settings = settings();
        settings.min_character_level = 50;
        let mut report = ExportReport::default();
        let good = data.build_good(&settings, &mut report, NOW_SECS * 1000);

        // Hu Tao is below the level filter, so in neither list; the Traveler
        // carries the element suffix in both.
        let keys: Vec<&str> = good.characters.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["TravelerAnemo"]);
        assert_eq!(
            good.gi_characters,
            Some(BTreeMap::from([(
                "TravelerAnemo".to_string(),
                extra(None, Some(1_601_510_400))
            )]))
        );

        // Characters left out of the export altogether take their extras along.
        settings.include_characters = false;
        let good = data.build_good(&settings, &mut report, NOW_SECS * 1000);
        assert_eq!(good.gi_characters, None);
    }

    #[test]
    fn the_extras_log_line_says_how_each_field_fared() {
        let mut friendship = FieldTally::default();
        friendship.check("HuTao", 10, true);
        friendship.check("TravelerAnemo", 0, false);
        friendship.check("Jean", 7, true);
        assert_eq!(
            friendship.describe("friendship"),
            "friendship 2/3 plausible (implausible: TravelerAnemo 0)"
        );

        let mut obtained = FieldTally::default();
        for (key, raw) in [("A", 1), ("B", 2), ("C", 3), ("D", 4)] {
            obtained.check(key, raw, false);
        }
        assert_eq!(
            obtained.describe("obtainedAt"),
            "obtainedAt 0/4 plausible (implausible: A 1, B 2, C 3, ...), so omitted"
        );

        assert_eq!(
            describe_character_extras("HuTao", &extra(Some(10), Some(1_646_092_800))),
            "HuTao friendship 10 obtained 2022-03-01"
        );
    }

    // -- the tracker's export settings ---------------------------------------------

    fn weapon_item(item_id: u32, guid: u64, level: u32) -> Item {
        let mut item = Item::new();
        item.item_id = item_id;
        item.guid = guid;
        let mut equip = teyvatme_protocol::r#gen::protos::Equip::new();
        let mut weapon = teyvatme_protocol::r#gen::protos::Weapon::new();
        weapon.level = level;
        equip.set_weapon(weapon);
        item.set_equip(equip);
        item
    }

    /// An artifact at `wire_level` (1 based: 1 is GOOD level 0).
    fn artifact_item(
        item_id: u32,
        guid: u64,
        wire_level: u32,
        substats: &[u32],
        unactivated: &[u32],
    ) -> Item {
        let mut item = Item::new();
        item.item_id = item_id;
        item.guid = guid;
        let mut equip = teyvatme_protocol::r#gen::protos::Equip::new();
        let mut reliquary = teyvatme_protocol::r#gen::protos::Reliquary::new();
        reliquary.level = wire_level;
        reliquary.main_prop_id = 10001;
        reliquary.append_prop_id_list = substats.to_vec();
        reliquary.unactivated_prop_id_list = unactivated.to_vec();
        equip.set_reliquary(reliquary);
        item.set_equip(equip);
        item
    }

    /// An inventory that every Genshin Optimizer default leaves something out
    /// of: a 1★ and a 2★ artifact and weapon, all unleveled, and a 5★
    /// three-liner with its fourth substat still unactivated, which is the
    /// piece `fake_initialize_4th_line` rewrites.
    fn low_rarity_inventory() -> PlayerData {
        let mut data = PlayerData::new(
            TestGameData {
                affix_map: roll_affixes(),
                artifact_map: r#""71510": {"set": "Adventurer", "slot": "Flower", "rarity": 1},
                                 "73510": {"set": "Lucky Dog", "slot": "Flower", "rarity": 2},
                                 "81524": {"set": "Crimson Witch of Flames", "slot": "Flower", "rarity": 5}"#,
                property_map: r#""10001": "Hp""#,
                weapon_map: r#""11101": {"name": "Dull Blade", "rarity": 1},
                               "11201": {"name": "Silver Sword", "rarity": 2},
                               "13501": {"name": "Staff of Homa", "rarity": 5}"#,
                ..Default::default()
            }
            .build(),
        );
        data.process_items(&[
            artifact_item(71510, 1, 1, &[], &[]),
            artifact_item(73510, 2, 1, &[201203], &[]),
            // Crit Rate, Crit DMG, ATK%; Energy Recharge unactivated.
            artifact_item(81524, 3, 1, &[501204, 501224, 501064], &[501234]),
            weapon_item(11101, 4, 1),
            weapon_item(11201, 5, 1),
            weapon_item(13501, 6, 90),
        ]);
        data
    }

    /// The Genshin Optimizer settings a user could have saved: the defaults,
    /// plus the 4th-line workaround switched on.
    fn optimizer_settings() -> ExportSettings {
        ExportSettings {
            fake_initialize_4th_line: true,
            ..ExportSettings::default()
        }
    }

    #[test]
    fn the_tracker_export_holds_every_rarity_and_level_and_never_fakes_a_4th_line() {
        let data = low_rarity_inventory();

        let (good, report) = data.export_at(&ExportSettings::for_tracker(), GOLDEN_TIMESTAMP_MS);
        assert!(report.is_empty(), "{}", report.summary());

        let mut artifacts: Vec<(u32, u32, usize, u32, usize)> = good
            .artifacts
            .iter()
            .map(|a| {
                (
                    a.rarity,
                    a.level,
                    a.substats.len(),
                    a.total_rolls,
                    a.unactivated_substats.len(),
                )
            })
            .collect();
        artifacts.sort();
        // (rarity, level, substats, rolls, unactivated): every piece, at its
        // real level, and the 5★ still a three-liner with its fourth line
        // unactivated.
        assert_eq!(
            artifacts,
            [(1, 0, 0, 0, 0), (2, 0, 1, 1, 0), (5, 0, 3, 3, 1)]
        );

        let mut weapons: Vec<(&str, u32)> = good
            .weapons
            .iter()
            .map(|w| (w.key.as_str(), w.level))
            .collect();
        weapons.sort();
        assert_eq!(
            weapons,
            [("DullBlade", 1), ("SilverSword", 1), ("StaffOfHoma", 90)]
        );

        assert_eq!(report.counts().artifacts, 3);
        assert_eq!(report.counts().weapons, 3);
    }

    #[test]
    fn the_tracker_export_ignores_the_users_optimizer_settings() {
        let data = low_rarity_inventory();

        // What the Genshin Optimizer file gets is unchanged: 3★ and up, and
        // the faked fourth line the user asked for.
        let (optimizer, _) = data.export_at(&optimizer_settings(), GOLDEN_TIMESTAMP_MS);
        assert_eq!(optimizer.weapons.len(), 1);
        assert_eq!(optimizer.artifacts.len(), 1);
        assert_eq!(optimizer.artifacts[0].level, 4);
        assert_eq!(optimizer.artifacts[0].substats.len(), 4);

        // The tracker's settings are fixed: nothing the user saved reaches
        // them.
        let (tracker, _) = data.export_at(&ExportSettings::for_tracker(), GOLDEN_TIMESTAMP_MS);
        assert_eq!(tracker.weapons.len(), 3);
        assert_eq!(tracker.artifacts.len(), 3);
        assert!(tracker.artifacts.iter().all(|a| a.level == 0));
        let tracker_settings = ExportSettings::for_tracker();
        assert!(!tracker_settings.fake_initialize_4th_line);
        assert!(
            tracker_settings.include_characters
                && tracker_settings.include_artifacts
                && tracker_settings.include_weapons
                && tracker_settings.include_materials
        );
    }

    // -- gi_rolls ----------------------------------------------------------------

    /// One artifact item id per rarity, 1★ to 5★.
    const ROLL_ARTIFACTS: &str = r#""71510": {"set": "Adventurer", "slot": "Flower", "rarity": 1},
        "73510": {"set": "Lucky Dog", "slot": "Flower", "rarity": 2},
        "74510": {"set": "Traveling Doctor", "slot": "Flower", "rarity": 3},
        "75510": {"set": "Instructor", "slot": "Flower", "rarity": 4},
        "81524": {"set": "Crimson Witch of Flames", "slot": "Flower", "rarity": 5}"#;

    fn roll_item_id(rarity: u64) -> u32 {
        match rarity {
            1 => 71510,
            2 => 73510,
            3 => 74510,
            4 => 75510,
            _ => 81524,
        }
    }

    /// Artifacts over every roll affix of the game, plus `extra_affixes`.
    fn roll_player_data(extra_affixes: &str) -> PlayerData {
        let affix_map: &'static str = if extra_affixes.is_empty() {
            roll_affixes()
        } else {
            Box::leak(format!("{}, {extra_affixes}", roll_affixes()).into_boxed_str())
        };
        PlayerData::new(
            TestGameData {
                affix_map,
                artifact_map: ROLL_ARTIFACTS,
                property_map: r#""10001": "Hp""#,
                ..Default::default()
            }
            .build(),
        )
    }

    /// The one artifact `data` exports with `settings`, as its file's JSON.
    fn exported_artifact(data: &PlayerData, settings: &ExportSettings) -> serde_json::Value {
        let (good, _) = data.export_at(settings, GOLDEN_TIMESTAMP_MS);
        assert_eq!(good.artifacts.len(), 1);
        let json = serde_json::to_string(&good.artifacts[0]).unwrap();
        serde_json::from_str(&json).unwrap()
    }

    /// Every number as an f64, so `21.0` and `21` compare equal.
    fn numeric(value: &serde_json::Value) -> serde_json::Value {
        use serde_json::Value;
        match value {
            Value::Number(number) => serde_json::json!(number.as_f64().unwrap()),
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

    #[test]
    fn every_contract_case_exports_its_substats_and_its_gi_rolls() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/gi-rolls-cases.json")).unwrap();
        assert_eq!(cases["contract"], "gi_rolls");
        assert_eq!(cases["version"], 1);
        let valid = cases["valid"].as_array().unwrap();
        assert!(!valid.is_empty());
        let ids = |value: &serde_json::Value| -> Vec<u32> {
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_u64().unwrap() as u32)
                .collect()
        };
        for case in valid {
            let name = case["name"].as_str().unwrap();
            let expected = &case["artifact"];
            let rarity = expected["rarity"].as_u64().unwrap();
            let level = expected["level"].as_u64().unwrap() as u32;

            let mut data = roll_player_data("");
            data.process_items(&[artifact_item(
                roll_item_id(rarity),
                7,
                level + 1,
                &ids(&case["affixIds"]),
                &ids(&case["unactivatedAffixIds"]),
            )]);
            let out = exported_artifact(&data, &ExportSettings::for_tracker());
            for key in [
                "rarity",
                "level",
                "substats",
                "totalRolls",
                "unactivatedSubstats",
                "gi_rolls",
            ] {
                assert_eq!(numeric(&out[key]), numeric(&expected[key]), "{name}: {key}");
            }
        }
    }

    #[test]
    fn an_unknown_roll_drops_gi_rolls_and_leaves_the_rest_as_it_was() {
        // 941001 is in the game data but not an artifact roll group.
        let mut data = roll_player_data(r#""941001": {"property": "CritRate", "value": 2.0}"#);
        let known = [501204, 501224, 501064, 501204];
        data.process_items(&[artifact_item(81524, 7, 9, &known, &[])]);
        let whole = exported_artifact(&data, &ExportSettings::for_tracker());
        assert_eq!(whole["gi_rolls"], "04142404");

        for unknown in [999_999, 941_001] {
            for at in [0, 2, 4] {
                let mut list = known.to_vec();
                list.insert(at, unknown);
                data.process_items(&[artifact_item(81524, 7, 9, &list, &[])]);
                let mut out = exported_artifact(&data, &ExportSettings::for_tracker());
                assert_eq!(out.get("gi_rolls"), None, "{unknown} at {at}");
                if unknown == 999_999 {
                    // Skipped as before: the same substats and roll count.
                    out["gi_rolls"] = whole["gi_rolls"].clone();
                    assert_eq!(out, whole, "{unknown} at {at}");
                }
            }
        }

        // No rolls: no key, never an empty string.
        data.process_items(&[artifact_item(81524, 7, 1, &[], &[])]);
        let out = exported_artifact(&data, &ExportSettings::for_tracker());
        assert_eq!(out.get("gi_rolls"), None);
    }

    #[test]
    fn a_roll_of_another_rarity_drops_gi_rolls_and_leaves_the_rest() {
        let mut data = roll_player_data("");
        // A 5★ whose last roll is a 4★ group's (401204, CRIT Rate 3.11).
        data.process_items(&[artifact_item(
            81524,
            7,
            9,
            &[501204, 501224, 501064, 401204],
            &[],
        )]);
        let out = exported_artifact(&data, &ExportSettings::for_tracker());
        assert_eq!(out.get("gi_rolls"), None);
        // Everything else is written as before: the roll still counts.
        assert_eq!(numeric(&out["totalRolls"]), serde_json::json!(4.0));
        assert_eq!(
            numeric(&out["substats"]),
            numeric(&serde_json::json!([
                {"key": "critRate_", "value": 7.0, "initialValue": 3.9},
                {"key": "critDMG_", "value": 7.8, "initialValue": 7.8},
                {"key": "atk_", "value": 5.8, "initialValue": 5.8},
            ]))
        );

        // A 4★ (75510) with a 5★ group's roll loses it too; its own keep it.
        let mut data = roll_player_data("");
        data.process_items(&[artifact_item(75510, 7, 5, &[401204, 501224], &[])]);
        let out = exported_artifact(&data, &ExportSettings::for_tracker());
        assert_eq!(out.get("gi_rolls"), None);
        data.process_items(&[artifact_item(75510, 7, 5, &[401204, 401224], &[])]);
        let out = exported_artifact(&data, &ExportSettings::for_tracker());
        assert_eq!(out["gi_rolls"], "0414");
    }

    #[test]
    fn a_saved_file_carries_gi_rolls_too() {
        // The user's Genshin Optimizer settings, not the tracker's.
        let data = golden_player_data(false);
        for settings in [ExportSettings::default(), optimizer_settings()] {
            let out = exported_artifact(&data, &settings);
            assert_eq!(out["gi_rolls"], "041404");
        }
    }

    #[test]
    fn a_faked_4th_line_drops_gi_rolls_and_only_there() {
        let mut data = low_rarity_inventory();
        // A 5★ four-liner the workaround leaves alone.
        data.process_items(&[artifact_item(
            81524,
            8,
            1,
            &[501204, 501224, 501064, 501234],
            &[],
        )]);
        let (good, _) = data.export_at(&optimizer_settings(), GOLDEN_TIMESTAMP_MS);
        assert_eq!(good.artifacts.len(), 2);
        for artifact in &good.artifacts {
            if artifact.level == 4 {
                // Rewritten from +0: its list would not match its substats.
                assert_eq!(artifact.gi_rolls, None);
            } else {
                assert_eq!(artifact.gi_rolls.as_deref(), Some("04142434"));
            }
        }
        // The tracker's export never fakes, so the three-liner keeps its rolls.
        let (tracker, _) = data.export_at(&ExportSettings::for_tracker(), GOLDEN_TIMESTAMP_MS);
        let three_liner = tracker
            .artifacts
            .iter()
            .find(|a| a.rarity == 5 && a.unactivated_substats.len() == 1)
            .unwrap();
        assert_eq!(three_liner.gi_rolls.as_deref(), Some("041424"));
    }

    #[test]
    fn live_sync_adds_sets_and_deletes_gi_rolls() {
        use crate::delta::{Change, diff};

        let at = |field: &str| -> crate::delta::Path {
            let mut path = vec!["artifacts".to_string(), "7".to_string()];
            if !field.is_empty() {
                path.push(field.to_string());
            }
            path
        };
        let mut data = roll_player_data("");
        let (_, _, before) = data.live_export(GOLDEN_TIMESTAMP_MS);

        // A new piece: added whole, its rolls with it.
        data.process_items(&[artifact_item(81524, 7, 1, &[501204, 501224, 501064], &[])]);
        let (_, _, added) = data.live_export(GOLDEN_TIMESTAMP_MS);
        let changes = diff(&before, &added);
        assert_eq!(changes.len(), 1);
        let Change::Add(path, item) = &changes[0] else {
            panic!("{changes:?}");
        };
        assert_eq!(path, &at(""));
        assert_eq!(item["gi_rolls"], "041424");

        // A level-up: one more roll, sent as a changed field.
        data.process_items(&[artifact_item(
            81524,
            7,
            5,
            &[501204, 501224, 501064, 501221],
            &[],
        )]);
        let (_, _, levelled) = data.live_export(GOLDEN_TIMESTAMP_MS);
        let changes = diff(&added, &levelled);
        assert!(
            changes.contains(&Change::Set(at("gi_rolls"), serde_json::json!("04142411"))),
            "{changes:?}"
        );
        assert!(changes.contains(&Change::Set(at("level"), serde_json::json!(4))));

        // A roll the data does not know: the key goes, as a delete.
        data.process_items(&[artifact_item(
            81524,
            7,
            5,
            &[501204, 501224, 501064, 501221, 999_999],
            &[],
        )]);
        let (_, _, unknown) = data.live_export(GOLDEN_TIMESTAMP_MS);
        assert_eq!(
            diff(&levelled, &unknown),
            vec![Change::Del(at("gi_rolls"), None)]
        );
    }

    #[test]
    fn every_roll_affix_in_the_test_data_ranks_as_its_last_digit() {
        // The fixture is the pinned table's rows; the game data crate checks
        // the same against the pinned file itself.
        let data = roll_player_data("");
        let rows: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/reliquary-roll-affixes.json"
        ))
        .unwrap();
        let rows = rows.as_object().unwrap();
        assert_eq!(rows.len(), 170);
        for id in rows.keys() {
            let id: u32 = id.parse().unwrap();
            assert_eq!(data.game_data.roll_tier(id), Some((id % 10) as u8), "{id}");
        }
    }

    #[test]
    fn a_weapon_without_a_level_is_counted_instead_of_uploaded_at_level_0() {
        let mut data = low_rarity_inventory();
        data.process_items(&[weapon_item(11101, 7, 0)]);

        let (good, report) = data.export_at(&ExportSettings::for_tracker(), GOLDEN_TIMESTAMP_MS);
        assert_eq!(good.weapons.len(), 3);
        assert!(good.weapons.iter().all(|w| w.level > 0));
        assert_eq!(report.summary(), "invalid_weapon_level: 1");
    }

    #[test]
    fn export_counts_read_like_the_game_counts() {
        let counts = ExportCounts {
            characters: 103,
            artifacts: 1_780,
            weapons: 1_122,
            materials: 1_547,
            achievements: 1_840,
        };
        assert_eq!(
            counts.to_string(),
            "103 characters, 1,780 artifacts, 1,122 weapons, 1,547 materials, 1,840 achievements"
        );
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1_000), "1,000");
        assert_eq!(group_thousands(1_234_567), "1,234,567");
    }

    /// Leyline only adds: every export, a Save/Copy file and a tracker
    /// upload alike, is still a GOOD file (`format` "GOOD", GOOD's keys) with
    /// `leyline` right after `source`, and nothing else new at the top.
    #[test]
    fn every_export_is_good_with_the_leyline_version() {
        let data = player_data();
        for settings in [ExportSettings::default(), ExportSettings::for_tracker()] {
            let good = data.export_at(&settings, NOW_SECS * 1000).0;
            let text = serde_json::to_string(&good).unwrap();
            assert!(
                text.starts_with(
                    r#"{"format":"GOOD","version":3,"source":"Teyvat.me","leyline":1,"characters":"#
                ),
                "{text}"
            );
            let json: serde_json::Value = serde_json::from_str(&text).unwrap();
            let mut keys: Vec<&str> = json
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "artifacts",
                    "characters",
                    "format",
                    "leyline",
                    "materials",
                    "source",
                    "timestamp",
                    "version",
                    "weapons"
                ],
                "{text}"
            );
            assert_eq!(json["leyline"], crate::LEYLINE_VERSION);
        }
    }

    /// A file from before Leyline (no `leyline`) still reads, and writing it
    /// back doesn't claim a version it never had.
    #[test]
    fn a_file_without_leyline_reads_and_stays_without_it() {
        let old = r#"{"format":"GOOD","version":3,"source":"Irminsul","characters":[],"artifacts":[],"weapons":[],"materials":{}}"#;
        let good: good::Good = serde_json::from_str(old).unwrap();
        assert_eq!(good.leyline, 0);
        assert_eq!(serde_json::to_string(&good).unwrap(), old);
    }

    /// Game data knowing three chests (tiers 1, 2 and 4) and the scenes the
    /// scene requests are checked against, with the chests switch on.
    /// Made-up ids throughout.
    fn chest_data() -> PlayerData {
        let mut data = PlayerData::new(
            TestGameData {
                exploration: r#""cities": [1], "reputation_cities": [1], "offerings": [1],
                    "areas": [1], "scene_points": {"3": [7], "5": [1], "6": [2]}"#,
                chests: r#""70211001": 1, "70211012": 2, "70290100": 4"#,
                chest_credit_reason: Some(39),
                ..Default::default()
            }
            .build(),
        );
        let mut item = Item::new();
        item.guid = (812_345_678_u64 << 32) | 5;
        item.item_id = 104_001;
        item.mut_material().count = 1;
        data.process_items(&[item]);
        data.set_clock(1_796_000_000);
        data.note_client_version(CLIENT_7_2);
        share_chests(&mut data, true);
        data
    }

    /// A running 7.2 client, as its token request names it.
    const CLIENT_7_2: &str = "OSRELWin7.2.0_R11111111_S22222222_D33333333";

    fn share_chests(data: &mut PlayerData, on: bool) {
        use crate::sharing::{CHESTS_ON, PartsOff, Sharing};
        data.set_sharing(Sharing {
            off: if on {
                PartsOff::from_names([CHESTS_ON])
            } else {
                PartsOff::from_names(["gi_chests"])
            },
            routes_by_uid: true,
        });
    }

    fn sighting(
        gadget: u32,
        group: u32,
        config: u32,
        state: u32,
    ) -> teyvatme_protocol::GadgetSighting {
        teyvatme_protocol::GadgetSighting {
            entity: 67_100_000 + config,
            gadget,
            group,
            config,
            state,
            position: [2310.123, 250.5, -760.344],
        }
    }

    fn chests_of(data: &PlayerData) -> serde_json::Value {
        let (good, _) = data.export_at(&ExportSettings::for_tracker(), NOW_SECS * 1000);
        serde_json::to_value(&good).unwrap()["gi_chests"].clone()
    }

    /// An opening notify as 7.2 sends it: the config at field 7, the scene
    /// at field 14 (the matcher puts the smaller value first).
    fn opening(group: u32, config: u32, scene: u32) -> teyvatme_protocol::ChestOpening {
        let mut others = [(7, config), (14, scene)];
        others.sort_unstable_by_key(|(_, value)| *value);
        teyvatme_protocol::ChestOpening {
            group,
            others,
            sent_ms: None,
        }
    }

    fn ask_world(data: &mut PlayerData, owner: u32) {
        for scene in [3, 5, 6] {
            data.note_scene_request(1649, teyvatme_protocol::SceneRequest { owner, scene });
        }
    }

    #[test]
    fn only_real_chests_are_seen_with_their_tier_and_the_newest_appearance() {
        let mut data = chest_data();
        // Nothing seen: no key (never `{}`, never empty lists).
        assert_eq!(chests_of(&data), serde_json::Value::Null);
        data.note_scene_entered(3);
        // A search point and an unknown gadget are not chests.
        assert_eq!(
            data.note_gadgets(&[sighting(70_360_001, 133_001_005, 5009, 0)]),
            0
        );
        assert_eq!(chests_of(&data), serde_json::Value::Null);
        assert_eq!(
            data.note_gadgets(&[
                sighting(70_211_012, 133_001_005, 5002, 101),
                sighting(70_211_001, 133_001_005, 5001, 0),
                sighting(70_360_001, 133_001_005, 5009, 0),
            ]),
            2
        );
        assert_eq!(
            chests_of(&data),
            serde_json::json!({ "seen": [
                [3, 133_001_005, 5001, 1, 2310.12, 250.5, -760.34, 0, 70_211_001],
                [3, 133_001_005, 5002, 2, 2310.12, 250.5, -760.34, 101, 70_211_012],
            ]})
        );
        // The same again changes nothing; a newer appearance wins.
        assert_eq!(
            data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]),
            0
        );
        let mut moved = sighting(70_211_012, 133_001_005, 5002, 0);
        moved.position = [1.0, -0.001, 3.456];
        assert_eq!(data.note_gadgets(&[moved]), 1);
        assert_eq!(
            chests_of(&data)["seen"][1],
            serde_json::json!([3, 133_001_005, 5002, 2, 1.0, 0.0, 3.46, 0, 70_211_012])
        );
        // A chest in the opened state is never listed as seen; a seen one
        // that appears opened is no longer closed: it leaves `seen` (and is
        // not counted as opened).
        assert_eq!(
            data.note_gadgets(&[sighting(70_290_100, 133_001_006, 6001, 102)]),
            0
        );
        assert_eq!(chests_of(&data)["seen"].as_array().unwrap().len(), 2);
        assert_eq!(
            data.note_gadgets(&[sighting(70_211_012, 133_001_005, 5002, 102)]),
            1
        );
        assert_eq!(
            chests_of(&data),
            serde_json::json!({ "seen": [[3, 133_001_005, 5001, 1, 2310.12, 250.5, -760.34, 0, 70_211_001]] })
        );
        // Tracker uploads only: a Genshin Optimizer export has none.
        let (file, _) = data.export_at(&ExportSettings::default(), NOW_SECS * 1000);
        assert!(file.gi_chests.is_none());
        let file: ExportSettings =
            serde_json::from_str(&serde_json::to_string(&ExportSettings::for_tracker()).unwrap())
                .unwrap();
        assert!(!file.chests, "never saved with the settings");
    }

    #[test]
    fn an_opening_is_believed_only_for_a_chest_seen_this_login_in_the_current_scene() {
        let mut data = chest_data();
        data.note_gadgets(&[
            sighting(70_211_001, 133_001_005, 5001, 0),
            sighting(70_211_012, 133_001_005, 5002, 101),
            sighting(70_290_100, 133_001_009, 2, 0),
        ]);
        // No scene entered yet: scene 0, and no opening is believed (its
        // scene could not be told from the config).
        assert_eq!(chests_of(&data)["seen"][0][0], 0);
        assert!(!data.note_chest_opening(opening(133_001_005, 5001, 3)));
        data.note_scene_entered(3);
        // Not seen (a search point, a crude chest): ignored.
        assert!(!data.note_chest_opening(opening(133_001_005, 5009, 3)));
        assert!(!data.note_chest_opening(opening(133_001_007, 5001, 3)));
        // Another scene than the one the player is in: ignored.
        assert!(!data.note_chest_opening(opening(133_001_005, 5001, 5)));
        data.set_clock(1_796_000_360);
        assert!(data.note_chest_opening(opening(133_001_005, 5001, 3)));
        // Opened once is not opened again.
        assert!(!data.note_chest_opening(opening(133_001_005, 5001, 3)));
        // A config below the scene number: the learned field tells them
        // apart.
        data.note_scene_entered(11);
        data.set_clock(1_796_000_720);
        assert!(data.note_chest_opening(opening(133_001_009, 2, 11)));
        let chests = chests_of(&data);
        assert_eq!(
            chests["opened"],
            serde_json::json!([
                [
                    3,
                    133_001_005,
                    5001,
                    1,
                    2310.12,
                    250.5,
                    -760.34,
                    1_796_000_360u64,
                    70_211_001
                ],
                [
                    11,
                    133_001_009,
                    2,
                    4,
                    2310.12,
                    250.5,
                    -760.34,
                    1_796_000_720u64,
                    70_290_100
                ],
            ])
        );
        // The same group's seen chest takes the scene the opening named.
        assert_eq!(
            chests["seen"],
            serde_json::json!([[
                3,
                133_001_005,
                5002,
                2,
                2310.12,
                250.5,
                -760.34,
                101,
                70_211_012
            ]])
        );
        // So does one of that group seen later, whatever scene is current.
        data.note_scene_entered(5);
        data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5003, 0)]);
        data.note_gadgets(&[sighting(70_211_001, 133_001_008, 8001, 0)]);
        let seen: Vec<(u64, u64)> = chests_of(&data)["seen"]
            .as_array()
            .unwrap()
            .iter()
            .map(|chest| (chest[0].as_u64().unwrap(), chest[2].as_u64().unwrap()))
            .collect();
        assert_eq!(
            seen,
            [(3, 5002), (3, 5003), (5, 8001)],
            "by scene, group, config"
        );
        // Each chest is in one list at most; a chest that appears closed
        // again after its opening is seen again, and leaves `opened`.
        assert_eq!(
            data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]),
            1
        );
        let chests = chests_of(&data);
        assert_eq!(chests["opened"].as_array().unwrap().len(), 1);
        assert!(
            chests["seen"]
                .as_array()
                .unwrap()
                .iter()
                .any(|chest| chest[2] == 5001)
        );
        // With every chest seen again, `opened` is left out, not `[]`.
        data.note_gadgets(&[sighting(70_290_100, 133_001_009, 2, 0)]);
        assert!(chests_of(&data).get("opened").is_none());
    }

    /// A search point's opening (config 7004 in scene 3) in a group whose
    /// real chest has config 3: read the other way round it would name that
    /// chest in scene 7004. It is never believed, before or after the scene
    /// field is learned.
    #[test]
    fn a_search_points_opening_never_opens_a_chest_of_its_group() {
        let mut data = chest_data();
        data.note_scene_entered(3);
        data.note_gadgets(&[sighting(70_211_001, 133_001_005, 3, 0)]);
        assert!(!data.note_chest_opening(opening(133_001_005, 7004, 3)));
        assert_eq!(chests_of(&data)["seen"].as_array().unwrap().len(), 1);
        assert!(chests_of(&data).get("opened").is_none());
        // Learned from a real chest's opening, then again.
        data.note_gadgets(&[sighting(70_211_001, 133_001_006, 6001, 0)]);
        assert!(data.note_chest_opening(opening(133_001_006, 6001, 3)));
        assert!(!data.note_chest_opening(opening(133_001_005, 7004, 3)));
        assert_eq!(chests_of(&data)["seen"][0][2], 3);
    }

    #[test]
    fn the_scene_field_is_learned_once_from_the_data() {
        let mut data = chest_data();
        data.note_scene_entered(3);
        data.note_gadgets(&[
            sighting(70_211_001, 133_001_005, 3, 0),
            sighting(70_211_001, 133_001_005, 5001, 0),
            sighting(70_211_001, 133_001_005, 5002, 0),
        ]);
        // Config and scene the same number: believed, nothing learned.
        assert!(data.note_chest_opening(opening(133_001_005, 3, 3)));
        // The fields swapped (the scene at 7, the config at 14): believed
        // the first time, and the scene field (7) is learned from it.
        let swapped = |config: u32| teyvatme_protocol::ChestOpening {
            group: 133_001_005,
            others: [(7, 3), (14, config)],
            sent_ms: None,
        };
        assert!(data.note_chest_opening(swapped(5001)));
        // From then on field 14 is never read as the scene.
        assert!(!data.note_chest_opening(opening(133_001_005, 5002, 3)));
        assert!(data.note_chest_opening(swapped(5002)));
        // A new login learns it again.
        data.reset();
        data.note_scene_entered(3);
        data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5002, 0)]);
        assert!(data.note_chest_opening(opening(133_001_005, 5002, 3)));
    }

    #[test]
    fn chests_are_recorded_in_the_players_own_world_only() {
        let mut data = chest_data();
        // A fresh login: the player's own world, recorded at once.
        data.note_scene_entered(3);
        assert_eq!(
            data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]),
            1
        );
        ask_world(&mut data, 812_345_678);
        assert_eq!(
            data.note_gadgets(&[sighting(70_211_012, 133_001_005, 5002, 0)]),
            1
        );
        // Co-op in another player's world: the same ids are the host's.
        data.note_scene_entered(3);
        ask_world(&mut data, 811_111_111);
        assert_eq!(
            data.note_gadgets(&[sighting(70_211_001, 133_001_006, 6001, 0)]),
            0
        );
        assert!(!data.note_chest_opening(opening(133_001_005, 5001, 3)));
        assert_eq!(chests_of(&data)["seen"].as_array().unwrap().len(), 2);
        assert!(chests_of(&data).get("opened").is_none());
        // Home again.
        data.note_scene_entered(3);
        ask_world(&mut data, 812_345_678);
        assert!(data.note_chest_opening(opening(133_001_005, 5001, 3)));
        assert_eq!(chests_of(&data)["opened"].as_array().unwrap().len(), 1);
    }

    /// Joining a host: the host's scene is entered and its entity-appears
    /// come before the scene requests that name the host. Everything they
    /// changed is undone exactly when the requests do.
    #[test]
    fn a_hosts_world_seen_before_the_requests_is_undone() {
        let mut data = chest_data();
        ask_world(&mut data, 812_345_678);
        data.note_scene_entered(3);
        data.note_gadgets(&[
            sighting(70_211_001, 133_001_005, 5001, 0),
            sighting(70_211_012, 133_001_005, 5002, 101),
            sighting(70_211_001, 133_001_007, 7001, 0),
        ]);
        assert!(data.note_chest_opening(opening(133_001_005, 5001, 3)));
        let before = chests_of(&data);
        // The host's world: the chest opened here is closed there, another
        // appears, one moves, one is opened by the host.
        data.note_scene_entered(3);
        let mut moved = sighting(70_211_012, 133_001_005, 5002, 0);
        moved.position = [1.0, 2.0, 3.0];
        assert_eq!(
            data.note_gadgets(&[
                sighting(70_211_001, 133_001_005, 5001, 0),
                sighting(70_211_001, 133_001_006, 6001, 0),
                moved,
            ]),
            3
        );
        assert!(data.note_chest_opening(opening(133_001_007, 7001, 3)));
        assert_ne!(chests_of(&data), before);
        ask_world(&mut data, 811_111_111);
        assert_eq!(chests_of(&data), before);
        // Nothing is recorded while there.
        assert_eq!(
            data.note_gadgets(&[sighting(70_211_001, 133_001_008, 8001, 0)]),
            0
        );
        // Home: recorded again, and an earlier scene's changes are not
        // undone by a later world change.
        data.note_scene_entered(3);
        ask_world(&mut data, 812_345_678);
        data.note_gadgets(&[sighting(70_211_001, 133_001_008, 8001, 0)]);
        data.note_scene_entered(5);
        ask_world(&mut data, 811_111_111);
        assert_eq!(chests_of(&data)["seen"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn chests_are_per_login_and_the_hand_over_carries_them() {
        let mut data = chest_data();
        ask_world(&mut data, 812_345_678);
        data.note_scene_entered(3);
        data.note_gadgets(&[
            sighting(70_211_001, 133_001_005, 5001, 0),
            sighting(70_211_012, 133_001_005, 5002, 0),
        ]);
        assert!(data.note_chest_opening(opening(133_001_005, 5001, 3)));
        let before = chests_of(&data);
        // The next process picks up the lists, and the current scene.
        let handover = data.handover();
        let mut next = chest_data();
        next.resume(handover.clone());
        assert_eq!(chests_of(&next), before);
        next.note_gadgets(&[sighting(70_211_001, 133_001_010, 1, 0)]);
        assert_eq!(chests_of(&next)["seen"][1][0], 3, "the scene came along");
        // A hand-over written before the chests existed reads as none.
        let mut old = serde_json::to_value(&handover).unwrap();
        old.as_object_mut().unwrap().remove("chests");
        let old: PlayerHandover = serde_json::from_value(old).unwrap();
        let mut next = chest_data();
        next.resume(old);
        assert_eq!(chests_of(&next), serde_json::Value::Null);
        // A hand-over that did not know whose world: nothing is recorded
        // until the scene requests say, then as ever.
        let mut unknown = chest_data();
        unknown.resume(chest_data().handover());
        assert!(!unknown.world_known());
        assert_eq!(
            unknown.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]),
            0
        );
        ask_world(&mut unknown, 812_345_678);
        assert_eq!(
            unknown.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]),
            1
        );
        // A new login starts both lists empty.
        data.reset();
        assert_eq!(chests_of(&data), serde_json::Value::Null);
    }

    #[test]
    fn the_lists_keep_their_newest_entries_up_to_the_limits() {
        let mut data = chest_data();
        data.note_scene_entered(3);
        let seen: Vec<_> = (0..chests::MAX_SEEN as u32 + 3)
            .map(|config| sighting(70_211_001, 133_001_005, config + 1, 0))
            .collect();
        data.note_gadgets(&seen);
        let listed = chests_of(&data)["seen"].as_array().unwrap().clone();
        assert_eq!(listed.len(), chests::MAX_SEEN);
        // The three seen first are the ones dropped.
        assert_eq!(listed[0][2], 4);
        for config in 4..(chests::MAX_OPENED as u32 + 6) {
            data.set_clock(1_796_000_000 + u64::from(config));
            assert!(data.note_chest_opening(opening(133_001_005, config, 3)));
        }
        let opened = chests_of(&data)["opened"].as_array().unwrap().clone();
        assert_eq!(opened.len(), chests::MAX_OPENED);
        assert_eq!(opened[0][2], 6, "the oldest openings dropped");
        assert_eq!(opened[0][7], 1_796_000_006u64);
    }

    /// Game data that knows a Seelie court, a monument and an hourglass
    /// beside the chests.
    fn object_data() -> PlayerData {
        let mut data = PlayerData::new(
            TestGameData {
                exploration: r#""cities": [1], "reputation_cities": [1], "offerings": [1],
                    "areas": [1], "scene_points": {"3": [7], "5": [1], "6": [2]}"#,
                chests: r#""70211001": 1"#,
                objects: r#""70710006": 1, "70330402": 2, "70330228": 4"#,
                ..Default::default()
            }
            .build(),
        );
        let mut item = Item::new();
        item.guid = (812_345_678_u64 << 32) | 5;
        item.item_id = 104_001;
        item.mut_material().count = 1;
        data.process_items(&[item]);
        data.set_clock(1_796_000_000);
        data
    }

    fn objects_of(data: &PlayerData) -> serde_json::Value {
        let (good, _) = data.export_at(&ExportSettings::for_tracker(), NOW_SECS * 1000);
        serde_json::to_value(&good).unwrap()["gi_objects"].clone()
    }

    fn appear(gadgets: &[teyvatme_protocol::GadgetSighting]) -> teyvatme_protocol::EntityAppear {
        teyvatme_protocol::EntityAppear {
            gadgets: gadgets.to_vec(),
            ..Default::default()
        }
    }

    /// A gadget state notify as 7.2 sends it: the entity at field 2, the
    /// state at 3 (absent when 0), a flag at 7.
    fn state_notify(config: u32, state: u32) -> teyvatme_protocol::GadgetState {
        let mut others = [(0, 0); 2];
        let mut count = 0;
        for (field, value) in [(3, state), (7, 1)] {
            if value != 0 {
                others[count] = (field, value);
                count += 1;
            }
        }
        teyvatme_protocol::GadgetState {
            entity: 67_100_000 + config,
            entity_field: 2,
            others,
            count: count as u8,
            sent_ms: None,
        }
    }

    #[test]
    fn world_objects_are_kept_with_the_state_last_seen() {
        let mut data = object_data();
        assert_eq!(objects_of(&data), serde_json::Value::Null);
        data.note_scene_entered(3);
        // A chest and an unknown gadget are not objects.
        let seen = appear(&[
            sighting(70_710_006, 133_309_394, 394_001, 0),
            sighting(70_330_402, 133_309_104, 104_001, 201),
            sighting(70_211_001, 133_001_005, 5001, 0),
            sighting(70_999_999, 133_001_005, 5009, 0),
        ]);
        assert_eq!(data.note_objects(&seen), 2);
        assert_eq!(
            objects_of(&data),
            serde_json::json!({"seen": [
                [3, 133_309_104, 104_001, 70_330_402, 2310.12, 250.5, -760.34, 201, 1_796_000_000u64, 2],
                [3, 133_309_394, 394_001, 70_710_006, 2310.12, 250.5, -760.34, 0, 1_796_000_000u64, 1],
            ]})
        );
        // Seen again as it was: nothing changes, the time stays.
        data.set_clock(1_796_000_500);
        assert_eq!(data.note_objects(&seen), 0);
        assert_eq!(objects_of(&data)["seen"][1][8], 1_796_000_000u64);
        // Seen in another state: the newest wins, with its time.
        let lit = appear(&[sighting(70_710_006, 133_309_394, 394_001, 203)]);
        assert_eq!(data.note_objects(&lit), 1);
        let listed = objects_of(&data);
        assert_eq!(listed["seen"][1][7], 203);
        assert_eq!(listed["seen"][1][8], 1_796_000_500u64);
        // Never in a saved file.
        let (file, _) = data.export_at(&ExportSettings::default(), NOW_SECS * 1000);
        assert!(file.gi_objects.is_none());
        // Switched off: what was held goes, and nothing is recorded.
        let mut off = crate::sharing::Sharing::default();
        off.off.set_shared(crate::sharing::Part::Objects, false);
        data.set_sharing(off);
        assert_eq!(objects_of(&data), serde_json::Value::Null);
        assert_eq!(data.note_objects(&seen), 0);
    }

    #[test]
    fn a_state_notify_is_believed_from_the_learned_command_only() {
        let mut data = object_data();
        data.note_scene_entered(3);
        ask_world(&mut data, 812_345_678);
        data.note_objects(&appear(&[
            sighting(70_330_228, 133_309_755, 755_001, 0),
            sighting(70_330_228, 133_309_755, 755_002, 0),
            sighting(70_710_006, 133_309_394, 394_001, 0),
        ]));
        let state_of = |data: &PlayerData, config: u64| {
            let listed = objects_of(data);
            let seen = listed["seen"].as_array().unwrap();
            seen.iter().find(|o| o[2] == config).unwrap()[7]
                .as_u64()
                .unwrap()
        };
        // The first reading of a command only waits; an entity that is no
        // held object is nothing.
        data.set_clock(1_796_000_010);
        assert!(!data.note_gadget_state(4303, state_notify(755_001, 201)));
        assert!(!data.note_gadget_state(4303, state_notify(999_999, 201)));
        assert_eq!(state_of(&data, 755_001), 0);
        // Another command naming the entity beside a number is not it.
        assert!(!data.note_gadget_state(25915, state_notify(755_002, 150)));
        // The second reading of the same command: learned, and both apply.
        data.set_clock(1_796_000_020);
        assert!(data.note_gadget_state(4303, state_notify(755_002, 202)));
        assert_eq!(state_of(&data, 755_001), 201);
        assert_eq!(state_of(&data, 755_002), 202);
        // From now on only that command, and a state of 0 (absent) too.
        assert!(!data.note_gadget_state(25915, state_notify(755_002, 150)));
        assert_eq!(state_of(&data, 755_002), 202);
        assert!(data.note_gadget_state(4303, state_notify(755_001, 203)));
        assert!(!data.note_gadget_state(4303, state_notify(755_001, 203)));
        assert!(data.note_gadget_state(4303, state_notify(755_002, 0)));
        assert_eq!(state_of(&data, 755_001), 203);
        assert_eq!(state_of(&data, 755_002), 0);
        // The entity in another field is not the learned notify.
        let mut moved = state_notify(394_001, 203);
        moved.entity_field = 9;
        assert!(!data.note_gadget_state(4303, moved));
        // A new scene: entity ids start over, so an old one names nothing.
        data.note_scene_entered(3);
        assert!(!data.note_gadget_state(4303, state_notify(394_001, 203)));
        assert_eq!(state_of(&data, 394_001), 0);
    }

    #[test]
    fn objects_ride_on_the_chest_send_and_follow_the_world_rules() {
        const T: u64 = 1_796_000_000;
        let mut data = object_data();
        data.note_scene_entered(3);
        ask_world(&mut data, 812_345_678);
        data.note_objects(&appear(&[sighting(70_710_006, 133_309_394, 394_001, 0)]));
        // A tracker that does not take objects gets none.
        assert_eq!(data.chest_news(T, false), ChestNews::Nothing);
        let ChestNews::News(chests, objects, upto) = data.chest_news(T, true) else {
            panic!("expected news");
        };
        assert!(chests.is_none());
        assert_eq!(objects.unwrap().seen.unwrap().len(), 1);
        data.chests_sent(upto);
        assert_eq!(data.chest_news(T, true), ChestNews::Nothing);
        // Only what changed since is news.
        data.note_objects(&appear(&[
            sighting(70_710_006, 133_309_394, 394_001, 0),
            sighting(70_330_402, 133_309_104, 104_001, 0),
        ]));
        let ChestNews::News(_, objects, upto) = data.chest_news(T, true) else {
            panic!("expected news");
        };
        let seen = objects.unwrap().seen.unwrap();
        assert_eq!((seen.len(), seen[0].config), (1, 104_001));
        data.chests_sent(upto);
        // Joining a host: what its world showed is held, then undone.
        data.note_scene_entered(3);
        data.note_objects(&appear(&[
            sighting(70_330_402, 133_309_104, 104_001, 201),
            sighting(70_330_228, 133_309_755, 755_001, 203),
        ]));
        assert_eq!(data.chest_news(T + 3, true), ChestNews::Held);
        ask_world(&mut data, 811_111_111);
        assert_eq!(data.chest_news(T + 3, true), ChestNews::Nothing);
        assert_eq!(
            data.note_objects(&appear(&[sighting(70_330_228, 133_309_755, 755_002, 0)])),
            0
        );
        let listed = objects_of(&data);
        assert_eq!(listed["seen"].as_array().unwrap().len(), 2);
        assert_eq!(listed["seen"][0][7], 0, "the host's lit monument is undone");
        // The hand-over carries them.
        let handover = serde_json::to_string(&data.handover()).unwrap();
        let mut next = object_data();
        next.resume(serde_json::from_str(&handover).unwrap());
        assert_eq!(objects_of(&next), listed);
    }

    /// The chest send: what the tracker has not stored yet, and nothing
    /// that may still turn out to be another player's world's.
    #[test]
    fn chest_news_is_what_the_tracker_has_not_stored() {
        const T: u64 = 1_796_000_000;
        let news = |data: &PlayerData, now: u64| match data.chest_news(now, false) {
            ChestNews::News(chests, _, upto) => (serde_json::to_value(&chests).unwrap(), upto),
            other => panic!("expected news, got {other:?}"),
        };
        let mut data = chest_data();
        assert_eq!(data.chest_news(T, false), ChestNews::Nothing);
        data.note_scene_entered(3);
        data.note_gadgets(&[
            sighting(70_211_001, 133_001_005, 5001, 0),
            sighting(70_211_012, 133_001_005, 5002, 0),
        ]);
        // Whose world this is has not been said at all yet.
        assert_eq!(data.chest_news(T + 60, false), ChestNews::Held);
        ask_world(&mut data, 812_345_678);
        let (first, upto) = news(&data, T);
        assert_eq!(first["seen"].as_array().unwrap().len(), 2);
        assert!(first.get("opened").is_none());
        // A send that failed changes nothing: the same news again.
        assert_eq!(news(&data, T).0, first);
        data.chests_sent(upto);
        assert_eq!(data.chest_news(T, false), ChestNews::Nothing);
        // The same chests appearing again as they were are no news.
        data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]);
        assert_eq!(data.chest_news(T, false), ChestNews::Nothing);
        // An opening: only that chest, in the snapshot's own shape.
        assert!(data.note_chest_opening(opening(133_001_005, 5001, 3)));
        let (second, upto) = news(&data, T);
        assert!(second.get("seen").is_none());
        assert_eq!(second["opened"], chests_of(&data)["opened"]);
        // Another opening before the answer: the next send carries both
        // (the first was never acknowledged), then nothing.
        assert!(data.note_chest_opening(opening(133_001_005, 5002, 3)));
        let (third, later) = news(&data, T);
        assert_eq!(third["opened"].as_array().unwrap().len(), 2);
        data.chests_sent(upto);
        let (fourth, _) = news(&data, T);
        assert_eq!(fourth["opened"].as_array().unwrap().len(), 1);
        assert_eq!(fourth["opened"][0][2], 5002);
        data.chests_sent(later);
        assert_eq!(data.chest_news(T, false), ChestNews::Nothing);
        // The whole lists still ride on the snapshot.
        assert_eq!(chests_of(&data)["opened"].as_array().unwrap().len(), 2);

        // A teleport in the same world brings no scene request: the chests
        // are held only for the settle time after the scene enter.
        data.note_scene_entered(3);
        data.note_gadgets(&[sighting(70_211_001, 133_001_007, 7001, 0)]);
        assert_eq!(
            data.chest_news(T + WORLD_SETTLE_SECS - 1, false),
            ChestNews::Held
        );
        assert_eq!(news(&data, T + WORLD_SETTLE_SECS).0["seen"][0][2], 7001);
        // A scene request naming the owner ends the wait at once.
        ask_world(&mut data, 812_345_678);
        let (_, upto) = news(&data, T + 1);
        data.chests_sent(upto);

        // Joining a host: what its world showed before the requests named
        // it is held, then undone, and never sent.
        data.note_scene_entered(3);
        data.note_gadgets(&[sighting(70_211_001, 133_001_009, 9001, 0)]);
        assert_eq!(data.chest_news(T + 3, false), ChestNews::Held);
        ask_world(&mut data, 811_111_111);
        assert_eq!(data.chest_news(T + 3, false), ChestNews::Nothing);
        assert_eq!(data.chest_news(T + 600, false), ChestNews::Nothing);
        // Home again: nothing of the host's world is news.
        data.note_scene_entered(3);
        ask_world(&mut data, 812_345_678);
        assert_eq!(data.chest_news(T + 700, false), ChestNews::Nothing);

        // The switch off: nothing goes.
        data.note_gadgets(&[sighting(70_211_001, 133_001_010, 10_001, 0)]);
        share_chests(&mut data, false);
        assert!(!matches!(
            data.chest_news(T + 800, false),
            ChestNews::News(..)
        ));
    }

    #[test]
    fn without_a_chest_table_there_is_no_gi_chests() {
        let mut data = PlayerData::new(TestGameData::default().build());
        share_chests(&mut data, true);
        data.set_clock(1_796_000_000);
        data.note_scene_entered(3);
        assert_eq!(
            data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]),
            0
        );
        assert!(!data.note_chest_opening(opening(133_001_005, 5001, 3)));
        assert_eq!(chests_of(&data), serde_json::Value::Null);
    }

    #[test]
    fn finished_achievements_export_the_counts_the_game_sent() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/gi-achievement-counts-fixture.json"
        ))
        .unwrap();
        let cases: Vec<&String> = fixture.as_object().unwrap().keys().collect();
        assert_eq!(cases, ["full", "noCounts", "single", "switchedOff"]);
        // Capture's own reader takes every case and writes the key back as
        // it was, ids ascending, or leaves it out.
        for case in cases {
            let good: good::Good = serde_json::from_value(fixture[case].clone()).unwrap();
            let written = serde_json::to_string(&serde_json::to_value(&good).unwrap()).unwrap();
            let written: serde_json::Value = serde_json::from_str(&written).unwrap();
            let (written, expected) = (
                &written["gi_achievement_counts"],
                &fixture[case]["gi_achievement_counts"],
            );
            assert_eq!(written, expected, "{case}");
            let ids = |value: &serde_json::Value| -> Vec<String> {
                value
                    .as_object()
                    .map(|map| map.keys().cloned().collect())
                    .unwrap_or_default()
            };
            assert_eq!(ids(written), ids(expected), "{case}: id order");
        }

        // The fixture's `full` case from held achievements: finished ones
        // with a count (equal to the goal, past it, on a goal of 1), and
        // none for an unfinished one, a finished one without a count, a
        // count of 0, or an id outside the contract's range.
        let count = |id, status, progress| Achievement {
            progress,
            ..achievement(id, status, (status >= 2).then_some(1_700_000_000))
        };
        let mut data = player_data();
        data.process_achievements(&[
            count(80001, 3, Some((1, 1))),
            count(80002, 3, None),
            count(81010, 2, Some((7, 1))),
            count(84017, 3, Some((5000, 5000))),
            count(84018, 3, Some((20_000_000, 20_000))),
            count(84019, 3, Some((20_000_000, 50_000))),
            count(84020, 1, Some((3, 10))),
            count(84021, 3, Some((0, 5))),
            count(86003, 3, Some((60, 60))),
            count(99999, 3, Some((u32::MAX, 1))),
            count(100_000, 3, Some((9, 1))),
        ]);
        let good = data
            .export_at(&ExportSettings::for_tracker(), 1_800_000_000_000)
            .0;
        let written = serde_json::to_value(&good).unwrap();
        assert_eq!(
            written["gi_achievement_counts"],
            fixture["full"]["gi_achievement_counts"]
        );
        assert_eq!(
            written["gi_achievement_progress"],
            fixture["full"]["gi_achievement_progress"]
        );
        // An update moves a finished one's count: the next export has it.
        assert_eq!(
            data.apply_achievement_updates(&[count(81010, 2, Some((8, 1)))]),
            0
        );
        let good = data
            .export_at(&ExportSettings::for_tracker(), 1_800_000_000_000)
            .0;
        assert_eq!(good.gi_achievement_counts.unwrap()[&81010], 8);

        // None with a count: the key is left out.
        let mut data = player_data();
        data.process_achievements(&[count(80001, 3, None), count(84020, 1, Some((3, 10)))]);
        let good = data
            .export_at(&ExportSettings::for_tracker(), 1_800_000_000_000)
            .0;
        assert!(good.gi_achievement_counts.is_none());
        assert!(
            !serde_json::to_value(&good)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("gi_achievement_counts")
        );
    }

    #[test]
    fn the_objects_contract_fixture_is_what_the_export_writes_and_reads() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/gi-objects-fixture.json"))
                .unwrap();
        // An upload: read and written back the same, but for the element
        // past the tenth, which a reader ignores.
        let good: good::Good = serde_json::from_value(fixture["upload"].clone()).unwrap();
        let written = serde_json::to_value(&good).unwrap();
        let mut expected = fixture["upload"]["gi_objects"].clone();
        for tuple in expected["seen"].as_array_mut().unwrap() {
            tuple.as_array_mut().unwrap().truncate(10);
        }
        assert_eq!(written["gi_objects"], expected);
        let families: Vec<u8> = good
            .gi_objects
            .unwrap()
            .seen
            .unwrap()
            .iter()
            .map(|object| object.family)
            .collect();
        assert_eq!(families, [6, 1, 2, 3, 4, 5, 7]);
        // A chest send with objects alone.
        let live = crate::live::ChestsRequest {
            v: 1,
            uid: Some(812_345_678),
            session: "FIXTUREsession01".to_string(),
            gi_chests: None,
            gi_objects: serde_json::from_value(fixture["live"]["gi_objects"].clone()).unwrap(),
        };
        assert_eq!(serde_json::to_value(&live).unwrap(), fixture["live"]);
        // Switched off: the key is absent and gi_off names it.
        let off: good::Good = serde_json::from_value(fixture["off"].clone()).unwrap();
        assert!(off.gi_objects.is_none());
        assert_eq!(off.gi_off, Some(vec!["gi_objects".to_string()]));
        // Fewer than 10 numbers is no object.
        assert!(serde_json::from_value::<good::Good>(fixture["tooShort"].clone()).is_err());
    }

    #[test]
    fn the_contract_fixture_is_what_the_export_writes_and_reads() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/gi-chests-fixture.json")).unwrap();
        // Capture's own reader (the upload button's export is parsed back)
        // takes every case, tuples longer than 8 included.
        let cases: Vec<&String> = fixture.as_object().unwrap().keys().collect();
        assert_eq!(cases, ["full", "openedOnly", "switchedOff", "withDrops"]);
        for case in cases {
            let good: good::Good = serde_json::from_value(fixture[case].clone()).unwrap();
            let written = serde_json::to_value(&good).unwrap();
            let (written, expected) = (&written["gi_chests"], &fixture[case]["gi_chests"]);
            if expected.is_null() {
                assert!(written.is_null(), "{case}");
                assert_eq!(good.gi_off, Some(vec!["gi_chests".to_string()]));
                continue;
            }
            // The upload button's way: parsed back and written as an upload.
            let uploaded: serde_json::Value =
                serde_json::from_str(&good.upload_json().unwrap()).unwrap();
            assert_eq!(&uploaded["gi_chests"], written, "{case}");
            for list in ["seen", "opened"] {
                let (written, expected) = (&written[list], &expected[list]);
                assert_eq!(written.is_null(), expected.is_null(), "{case} {list}");
                let (written, expected) = (
                    written.as_array().cloned().unwrap_or_default(),
                    expected.as_array().cloned().unwrap_or_default(),
                );
                assert_eq!(written.len(), expected.len(), "{case} {list}");
                for (out, inp) in written.iter().zip(&expected) {
                    let (out, inp) = (out.as_array().unwrap(), inp.as_array().unwrap());
                    // The first 8 numbers as they were; the gadget id and
                    // the drops kept (a 9th number of another case is a
                    // gadget id to this reader too).
                    assert_eq!(out.len(), inp.len(), "{case} {list}");
                    for (a, b) in out[..8].iter().zip(inp) {
                        assert_eq!(a.as_f64(), b.as_f64(), "{case} {list}");
                    }
                    assert_eq!(out[8..], inp[8..], "{case} {list}");
                    // Integers stay integers.
                    for at in [0, 1, 2, 3, 7] {
                        assert!(out[at].is_u64(), "{case} {list} {at}");
                    }
                }
            }
        }
        // A reader skips an element of an unexpected type and ignores a
        // malformed drops array as a whole, never the tuple.
        for (tuple, gadget, drops) in [
            ("[3, 1, 2, 1, 1.0, 2.0, 3.0, 9, 1.5]", None, None),
            ("[3, 1, 2, 1, 1.0, 2.0, 3.0, 9, [201, 2]]", None, None),
            (
                "[3, 1, 2, 1, 1.0, 2.0, 3.0, 9, 70, [201, 2, 202]]",
                Some(70),
                None,
            ),
            (
                "[3, 1, 2, 1, 1.0, 2.0, 3.0, 9, 70, [201, 0]]",
                Some(70),
                None,
            ),
            (
                "[3, 1, 2, 1, 1.0, 2.0, 3.0, 9, 70, [201, 2.5]]",
                Some(70),
                None,
            ),
            ("[3, 1, 2, 1, 1.0, 2.0, 3.0, 9, 70, []]", Some(70), None),
            (
                "[3, 1, 2, 1, 1.0, 2.0, 3.0, 9, 70, \"x\", 4]",
                Some(70),
                None,
            ),
            (
                "[3, 1, 2, 1, 1.0, 2.0, 3.0, 9, 70, [201, 2], 4]",
                Some(70),
                Some(vec![201, 2]),
            ),
        ] {
            let chest: good::GiChest = serde_json::from_str(tuple).unwrap();
            assert_eq!(
                (chest.last, chest.gadget, chest.drops),
                (9, gadget, drops),
                "{tuple}"
            );
        }
        let many: Vec<u32> = (0..33).flat_map(|n| [100_000 + n, 1]).collect();
        let chest: good::GiChest =
            serde_json::from_str(&format!("[3, 1, 2, 1, 1.0, 2.0, 3.0, 9, 70, {many:?}]")).unwrap();
        assert_eq!(chest.drops, None, "more than 32 pairs");
        // Fewer than 8 numbers is no chest.
        assert!(
            serde_json::from_str::<good::GiChest>("[3, 133001005, 5001, 1, 1.0, 2.0, 3.0]")
                .is_err()
        );
        assert!(serde_json::from_str::<good::GiChests>(r#"{"seen": [[3, 1, 2, 9]]}"#).is_err());
        // What the export writes has the fixture's shape: an opened chest
        // with its scene, a seen one in scene 0 before any scene enter.
        let mut data = chest_data();
        data.note_gadgets(&[
            sighting(70_211_012, 133_002_011, 11_003, 101),
            sighting(70_211_001, 133_001_007, 7004, 0),
        ]);
        data.note_scene_entered(3);
        data.note_chest_opening(opening(133_001_007, 7004, 3));
        let chests = chests_of(&data);
        assert_eq!(chests["seen"][0][0], 0);
        assert_eq!(chests["seen"][0][7], 101);
        assert_eq!(chests["seen"][0][8], 70_211_012);
        assert_eq!(chests["opened"][0][0], 3);
        assert_eq!(chests["opened"][0][7], 1_796_000_000u64);
        assert_eq!(chests["opened"][0][8], 70_211_001);
        // Nothing tied to that opening: no drops element, never `[]`.
        assert_eq!(chests["opened"][0].as_array().unwrap().len(), 9);
    }

    fn drop(entity: u32, owner: u32, item: u32, count: u32) -> teyvatme_protocol::DropSighting {
        teyvatme_protocol::DropSighting {
            entity,
            owner,
            item,
            count,
        }
    }

    fn dropped(
        at_ms: u64,
        drops: Vec<teyvatme_protocol::DropSighting>,
    ) -> teyvatme_protocol::EntityAppear {
        teyvatme_protocol::EntityAppear {
            gadgets: Vec::new(),
            drops,
            sent_ms: Some(at_ms),
        }
    }

    fn credit(
        reason: u32,
        at_ms: Option<u64>,
        items: &[(u32, u32)],
    ) -> teyvatme_protocol::ItemHint {
        teyvatme_protocol::ItemHint {
            reason,
            items: items.to_vec(),
            sent_ms: at_ms,
        }
    }

    fn opening_at(
        group: u32,
        config: u32,
        scene: u32,
        at_ms: u64,
    ) -> teyvatme_protocol::ChestOpening {
        teyvatme_protocol::ChestOpening {
            sent_ms: Some(at_ms),
            ..opening(group, config, scene)
        }
    }

    /// The chest of config 5001 (entity 67,105,001) seen in scene 3.
    fn one_chest_seen() -> PlayerData {
        let mut data = chest_data();
        data.note_scene_entered(3);
        data.note_gadgets(&[
            sighting(70_211_001, 133_001_005, 5001, 0),
            sighting(70_211_012, 133_001_005, 5002, 0),
        ]);
        data
    }

    const OPENED_MS: u64 = 1_796_000_100_250;

    #[test]
    fn an_opened_chest_lists_its_ground_drops_and_its_credits() {
        let mut data = one_chest_seen();
        // Before the opening notify, in its millisecond: the ground drops
        // (one shown twice), a drop of another chest, and the credits: two
        // of the chest reason, one of another reason, one too early.
        data.note_entity_appear(&dropped(
            OPENED_MS,
            vec![
                drop(68_000_001, 67_105_001, 104_002, 3),
                drop(68_000_002, 67_105_001, 15_401, 1),
                drop(68_000_003, 67_105_001, 104_002, 2),
                drop(68_000_004, 67_105_002, 104_003, 9),
            ],
        ));
        data.note_entity_appear(&dropped(
            OPENED_MS,
            vec![drop(68_000_001, 67_105_001, 104_002, 3)],
        ));
        data.note_item_hint(&credit(39, Some(OPENED_MS - 1_500), &[(202, 77)]));
        data.note_item_hint(&credit(39, Some(OPENED_MS - 10), &[(202, 1234), (201, 2)]));
        data.note_item_hint(&credit(42, Some(OPENED_MS - 10), &[(202, 150)]));
        data.note_item_hint(&credit(39, Some(OPENED_MS), &[(201, 3)]));
        assert!(data.note_chest_opening(opening_at(133_001_005, 5001, 3, OPENED_MS)));
        let opened = &chests_of(&data)["opened"][0];
        assert_eq!(opened[7], 1_796_000_100u64);
        assert_eq!(opened[8], 70_211_001);
        assert_eq!(
            opened[9],
            serde_json::json!([201, 5, 202, 1234, 15_401, 1, 104_002, 5])
        );
        // Seen chests never carry drops.
        assert_eq!(chests_of(&data)["seen"][0].as_array().unwrap().len(), 9);
        // The credits were spent: the other chest's opening a second later
        // gets its own ground drop only.
        assert!(data.note_chest_opening(opening_at(133_001_005, 5002, 3, OPENED_MS + 900)));
        assert_eq!(
            chests_of(&data)["opened"][1][9],
            serde_json::json!([104_003, 9])
        );
    }

    #[test]
    fn drops_are_tied_only_as_the_contract_says() {
        // No send time on the opening's header: ground drops count, credits
        // do not.
        let mut data = one_chest_seen();
        data.note_entity_appear(&dropped(
            OPENED_MS,
            vec![drop(68_000_001, 67_105_001, 104_002, 3)],
        ));
        data.note_item_hint(&credit(39, Some(OPENED_MS), &[(202, 1234)]));
        data.set_clock(OPENED_MS / 1000);
        assert!(data.note_chest_opening(opening(133_001_005, 5001, 3)));
        assert_eq!(
            chests_of(&data)["opened"][0][9],
            serde_json::json!([104_002, 3])
        );
        // No running client's version known (and no pinned reason): none.
        let mut data = PlayerData::new(
            TestGameData {
                chests: r#""70211001": 1"#,
                ..Default::default()
            }
            .build(),
        );
        share_chests(&mut data, true);
        data.note_scene_entered(3);
        data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]);
        data.note_entity_appear(&dropped(
            OPENED_MS,
            vec![drop(68_000_001, 67_105_001, 104_002, 3)],
        ));
        data.note_item_hint(&credit(39, Some(OPENED_MS), &[(202, 1234)]));
        assert!(data.note_chest_opening(opening_at(133_001_005, 5001, 3, OPENED_MS)));
        assert_eq!(
            chests_of(&data)["opened"][0][9],
            serde_json::json!([104_002, 3])
        );
        // Ground drops older than 5 s, or from before a scene enter, are
        // not this opening's; nothing tied leaves the element out.
        let mut data = one_chest_seen();
        data.note_entity_appear(&dropped(
            OPENED_MS - 6_000,
            vec![drop(68_000_001, 67_105_001, 104_002, 3)],
        ));
        assert!(data.note_chest_opening(opening_at(133_001_005, 5001, 3, OPENED_MS)));
        assert_eq!(chests_of(&data)["opened"][0].as_array().unwrap().len(), 9);
        let mut data = one_chest_seen();
        data.note_entity_appear(&dropped(
            OPENED_MS,
            vec![drop(68_000_001, 67_105_001, 104_002, 3)],
        ));
        data.note_scene_entered(3);
        data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]);
        assert!(data.note_chest_opening(opening_at(133_001_005, 5001, 3, OPENED_MS)));
        assert_eq!(chests_of(&data)["opened"][0].as_array().unwrap().len(), 9);
        // At most 32 pairs, by item id; at most 32 items held per owner.
        let mut data = one_chest_seen();
        let many: Vec<_> = (0..40)
            .map(|n| drop(68_000_100 + n, 67_105_001, 100_000 + n, 1))
            .collect();
        data.note_entity_appear(&dropped(OPENED_MS, many));
        let credits: Vec<(u32, u32)> = (0..40).map(|n| (200_000 + n, 2)).collect();
        data.note_item_hint(&credit(39, Some(OPENED_MS), &credits));
        assert!(data.note_chest_opening(opening_at(133_001_005, 5001, 3, OPENED_MS)));
        let pairs = chests_of(&data)["opened"][0][9].as_array().unwrap().clone();
        assert_eq!(pairs.len(), 64);
        assert_eq!(pairs[0], 100_000);
        assert_eq!(pairs[62], 100_031);
        // Nothing is held while the switch is off, nor in another world.
        let mut data = one_chest_seen();
        share_chests(&mut data, false);
        data.note_entity_appear(&dropped(
            OPENED_MS,
            vec![drop(68_000_001, 67_105_001, 104_002, 3)],
        ));
        data.note_item_hint(&credit(39, Some(OPENED_MS), &[(202, 1234)]));
        share_chests(&mut data, true);
        data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]);
        assert!(data.note_chest_opening(opening_at(133_001_005, 5001, 3, OPENED_MS)));
        assert_eq!(chests_of(&data)["opened"][0].as_array().unwrap().len(), 9);
    }

    /// One chest seen, a ground drop and a reason-39 credit in the opening's
    /// millisecond, opened: what its drops element says.
    fn opened_drops(data: &mut PlayerData) -> serde_json::Value {
        data.note_entity_appear(&dropped(
            OPENED_MS,
            vec![drop(68_000_001, 67_105_001, 104_002, 3)],
        ));
        data.note_item_hint(&credit(39, Some(OPENED_MS), &[(202, 1234)]));
        assert!(data.note_chest_opening(opening_at(133_001_005, 5001, 3, OPENED_MS)));
        chests_of(data)["opened"][0][9].clone()
    }

    #[test]
    fn the_credit_reason_follows_the_running_client_not_the_pinned_data() {
        let tied = serde_json::json!([202, 1234, 104_002, 3]);
        let ground_only = serde_json::json!([104_002, 3]);
        // A running 7.2 client: the credits are tied.
        let mut data = one_chest_seen();
        assert_eq!(data.chest_credit_reason(), Some(39));
        assert_eq!(opened_drops(&mut data), tied);
        // The client's version unknown, though the pinned data (7.2) has a
        // reason: no credits, the ground drops still.
        let mut data = one_chest_seen();
        data.client_version = None;
        assert_eq!(data.chest_credit_reason(), None);
        assert_eq!(opened_drops(&mut data), ground_only);
        // A client with no pinned reason (the next version before a Capture
        // release): none either.
        let mut data = one_chest_seen();
        data.note_client_version("OSRELWin7.3.0_R11111111_S22222222_D33333333");
        assert_eq!(data.chest_credit_reason(), None);
        assert_eq!(opened_drops(&mut data), ground_only);
        // Something that names no version: none.
        data.note_client_version("not a version");
        assert_eq!(data.chest_credit_reason(), None);
        // The token request's claim reaches the data through the decode
        // helper, and a login's reset keeps it (the request comes first).
        let mut data = one_chest_seen();
        data.client_version = None;
        crate::decode::note_client_version(
            &mut data,
            &[(
                1,
                teyvatme_protocol::CommandMatch::ClientVersion(CLIENT_7_2.to_owned()),
            )],
        );
        data.reset();
        assert_eq!(data.chest_credit_reason(), Some(39));
    }

    #[test]
    fn the_hand_over_carries_the_running_clients_version() {
        // Carried: the next process ties credits at once.
        let data = one_chest_seen();
        let mut next = PlayerData::new(AnimeGameData::new());
        next.resume(data.handover());
        assert_eq!(next.chest_credit_reason(), Some(39));
        // From a build that did not carry it: none until the next login's
        // token request names it.
        let mut old = serde_json::to_value(data.handover()).unwrap();
        old.as_object_mut().unwrap().remove("client_version");
        let mut next = one_chest_seen();
        next.resume(serde_json::from_value(old).unwrap());
        assert_eq!(next.chest_credit_reason(), None);
        next.note_client_version(CLIENT_7_2);
        assert_eq!(next.chest_credit_reason(), Some(39));
    }

    #[test]
    fn the_hand_over_keeps_the_gadget_and_the_drops() {
        let mut data = one_chest_seen();
        data.note_entity_appear(&dropped(
            OPENED_MS,
            vec![drop(68_000_001, 67_105_001, 104_002, 3)],
        ));
        assert!(data.note_chest_opening(opening_at(133_001_005, 5001, 3, OPENED_MS)));
        let before = chests_of(&data);
        let mut next = chest_data();
        next.resume(data.handover());
        assert_eq!(chests_of(&next), before);
        assert_eq!(before["opened"][0][9], serde_json::json!([104_002, 3]));
        assert_eq!(before["seen"][0][8], 70_211_012);
        // A seen chest handed over by a build that did not keep its entity
        // and gadget: read, with no gadget element.
        let mut old = serde_json::to_value(data.handover()).unwrap();
        let seen = &mut old["chests"]["seen"][0][1];
        seen.as_object_mut().unwrap().remove("entity");
        seen.as_object_mut().unwrap().remove("gadget");
        let mut next = chest_data();
        next.resume(serde_json::from_value(old).unwrap());
        assert_eq!(chests_of(&next)["seen"][0].as_array().unwrap().len(), 8);
    }

    #[test]
    fn chests_reach_the_upload_only_while_shared() {
        use crate::sharing::Part;
        let mut data = chest_data();
        data.note_gadgets(&[sighting(70_211_001, 133_001_005, 5001, 0)]);
        let (good, _, keyed) = data.live_export(NOW_SECS * 1000);
        assert!(good.gi_chests.is_some());
        assert_eq!(good.gi_off, Some(Vec::new()));
        // No batch path, no fingerprint: it rides on snapshots alone.
        assert!(
            keyed
                .entries
                .keys()
                .all(|path| path.first().is_none_or(|root| root != "gi_chests"))
        );
        assert!(!keyed.unbatched.0.contains_key("gi_chests"));
        // Switched off: the key is left out, gi_off names it, and what was
        // held is forgotten.
        share_chests(&mut data, false);
        let (good, _, _) = data.live_export(NOW_SECS * 1000);
        assert!(good.gi_chests.is_none());
        assert!(
            good.gi_off
                .as_ref()
                .unwrap()
                .contains(&Part::Chests.name().to_string())
        );
        share_chests(&mut data, true);
        assert_eq!(chests_of(&data), serde_json::Value::Null);
    }

    /// With the switch off nothing happens at all: nothing recorded, no
    /// change for live sync, so a login with nothing else open sends nothing
    /// at its end. Switched on mid-session, recording starts from then.
    #[test]
    fn nothing_happens_while_the_chests_switch_is_off() {
        use crate::live::{Action, ImportAnswer, LiveSync, Reason};
        let mut data = chest_data();
        share_chests(&mut data, false);
        let mut live = LiveSync::new();
        live.note_full_send();
        let (_, _, keyed) = data.live_export(NOW_SECS * 1000);
        let ticket = live.snapshot_started(Reason::Login, keyed);
        live.snapshot_answered(
            ticket,
            Some(ImportAnswer {
                base: Some("k1".into()),
                watching: false,
            }),
            0,
        );
        let classified = crate::decode::classify_commands(&chest_commands());
        let applied = crate::decode::apply_commands(&mut data, classified);
        assert!(!applied.chests && !applied.any());
        if applied.chests {
            live.note_chests_change();
        }
        assert_eq!(chests_of(&data), serde_json::Value::Null);
        live.note_connection_ended();
        assert_eq!(live.next_tick_ms(true, 1), None);
        assert_eq!(live.tick(true, true, 1, || None), Action::Nothing);
        // Switched on: nothing was held; the same messages are recorded
        // from then.
        share_chests(&mut data, true);
        assert_eq!(chests_of(&data), serde_json::Value::Null);
        let classified = crate::decode::classify_commands(&chest_commands());
        let applied = crate::decode::apply_commands(&mut data, classified);
        assert!(applied.chests);
        assert_eq!(chests_of(&data)["opened"].as_array().unwrap().len(), 1);
    }

    /// A scene enter (scene 3), an entity-appear with one chest, a ground
    /// drop and a credit of its opening, and the opening (header `sent_ms`
    /// when given), as the game sends them; made-up values.
    fn chest_commands_at(sent_ms: Option<u64>) -> Vec<teyvatme_protocol::GameCommand> {
        use teyvatme_protocol::GameCommand;
        fn varint(out: &mut Vec<u8>, mut value: u64) {
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    return;
                }
                out.push(byte | 0x80);
            }
        }
        fn number(out: &mut Vec<u8>, field: u64, value: u64) {
            varint(out, field << 3);
            varint(out, value);
        }
        fn bytes(out: &mut Vec<u8>, field: u64, body: &[u8]) {
            varint(out, (field << 3) | 2);
            varint(out, body.len() as u64);
            out.extend_from_slice(body);
        }
        let mut header = Vec::new();
        number(&mut header, 1, 7);
        if let Some(ms) = sent_ms {
            number(&mut header, 6, ms);
        }
        let command = |id: u16, data: Vec<u8>| GameCommand {
            command_id: id,
            header_len: header.len() as u16,
            data_len: data.len() as u32,
            proto_header: header.clone(),
            proto_data: data,
            sent: false,
        };
        let mut enter = Vec::new();
        number(&mut enter, 1, 9715);
        bytes(&mut enter, 293, b"3-812345678-1796000000-41");
        let mut vector = Vec::new();
        for (field, value) in [(1u64, 10.5f32), (2, 20.0), (3, -30.25)] {
            varint(&mut vector, (field << 3) | 5);
            vector.extend_from_slice(&value.to_bits().to_le_bytes());
        }
        let mut motion = Vec::new();
        bytes(&mut motion, 1, &vector);
        let mut details = Vec::new();
        number(&mut details, 1, 70_211_001);
        number(&mut details, 2, 133_001_005);
        number(&mut details, 3, 5001);
        let mut entity = Vec::new();
        number(&mut entity, 1, 4);
        number(&mut entity, 2, 67_109_000);
        bytes(&mut entity, 4, &motion);
        bytes(&mut entity, 13, &details);
        let mut appear = Vec::new();
        bytes(&mut appear, 2, &entity);
        number(&mut appear, 9, 1);
        let mut material = Vec::new();
        number(&mut material, 1, 3);
        let mut item = Vec::new();
        number(&mut item, 1, 104_002);
        bytes(&mut item, 5, &material);
        let mut trifle = Vec::new();
        bytes(&mut trifle, 1, &item);
        let mut details = Vec::new();
        number(&mut details, 1, 70_600_041);
        number(&mut details, 4, 67_109_000);
        number(&mut details, 5, 5);
        bytes(&mut details, 67, &trifle);
        let mut entity = Vec::new();
        number(&mut entity, 1, 4);
        number(&mut entity, 2, 67_110_001);
        bytes(&mut entity, 4, &motion);
        bytes(&mut entity, 13, &details);
        let mut ground = Vec::new();
        bytes(&mut ground, 2, &entity);
        number(&mut ground, 9, 12);
        let mut entry = Vec::new();
        number(&mut entry, 1, 202);
        number(&mut entry, 2, 1234);
        let mut credit = Vec::new();
        number(&mut credit, 5, 39);
        bytes(&mut credit, 9, &entry);
        let mut open = Vec::new();
        number(&mut open, 1, 133_001_005);
        number(&mut open, 7, 5001);
        number(&mut open, 14, 3);
        vec![
            command(27_748, enter),
            command(4469, appear),
            command(4469, ground),
            command(5662, credit),
            command(22_094, open),
        ]
    }

    fn chest_commands() -> Vec<teyvatme_protocol::GameCommand> {
        chest_commands_at(None)
    }

    #[test]
    fn chest_messages_are_read_beside_the_rest_and_start_nothing() {
        let commands = chest_commands_at(Some(1_796_000_099_999));
        let classified = crate::decode::classify_commands(&commands[..2]);
        assert!(
            classified.iter().any(|(_, found)| matches!(
                found,
                teyvatme_protocol::CommandMatch::SceneEntered(3)
            ))
        );
        assert_eq!(crate::decode::changes_in(&classified), 0);
        let mut data = chest_data();
        let applied = crate::decode::apply_commands(&mut data, classified);
        assert!(applied.chests);
        assert!(!applied.any(), "no class stamped, nothing for live sync");
        assert_eq!(
            chests_of(&data)["seen"],
            serde_json::json!([[3, 133_001_005, 5001, 1, 10.5, 20.0, -30.25, 0, 70_211_001]])
        );
        // The opening's time is its header's send time, not the clock; it
        // lists the ground drop and the credit.
        data.set_clock(1_796_000_500);
        let classified = crate::decode::classify_commands(&commands[2..]);
        assert_eq!(crate::decode::changes_in(&classified), 0);
        let applied = crate::decode::apply_commands(&mut data, classified);
        assert!(applied.chests && !applied.any());
        let opened = &chests_of(&data)["opened"][0];
        assert_eq!(opened[7], 1_796_000_099u64);
        assert_eq!(opened[9], serde_json::json!([202, 1234, 104_002, 3]));
        // Without one: the packet's capture time (the clock the caller set
        // from it), and no credit tied.
        let commands = chest_commands_at(None);
        let mut data = chest_data();
        crate::decode::apply_commands(&mut data, crate::decode::classify_commands(&commands[..2]));
        data.set_clock(1_796_000_123);
        crate::decode::apply_commands(&mut data, crate::decode::classify_commands(&commands[2..]));
        let opened = &chests_of(&data)["opened"][0];
        assert_eq!(opened[7], 1_796_000_123u64);
        assert_eq!(opened[9], serde_json::json!([104_002, 3]));
    }

    #[test]
    fn chest_messages_inside_a_union_are_read_too() {
        use teyvatme_protocol::{CommandMatch, GameCommand};
        fn varint(out: &mut Vec<u8>, mut value: u64) {
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    return;
                }
                out.push(byte | 0x80);
            }
        }
        fn bytes(out: &mut Vec<u8>, field: u64, body: &[u8]) {
            varint(out, (field << 3) | 2);
            varint(out, body.len() as u64);
            out.extend_from_slice(body);
        }
        let commands = chest_commands_at(Some(1_796_000_099_999));
        let [enter, appear, ground, _credit, open] = &commands[..] else {
            panic!("five chest commands");
        };
        // One entity-appear holding the chest and the drop it owns: the
        // chest's list entry (its appear type left off) before the drop's
        // message (its entry and the dropped things' appear type).
        let chest_entry = appear
            .proto_data
            .strip_suffix(&[9 << 3, 1])
            .expect("the appear type closes the chest's message");
        let both = [chest_entry, &ground.proto_data[..]].concat();
        // The union (7.1's layout: entries on field 8, an id on 13 and a
        // body on 6), sent with a header of its own; its commands have none.
        let mut union = Vec::new();
        for (id, body) in [(4469u64, &both), (22_094, &open.proto_data)] {
            let mut entry = Vec::new();
            varint(&mut entry, 13 << 3);
            varint(&mut entry, id);
            bytes(&mut entry, 6, body);
            bytes(&mut union, 8, &entry);
        }
        let union = GameCommand {
            command_id: 2246,
            data_len: union.len() as u32,
            proto_data: union,
            ..enter.clone()
        };
        let classified = crate::decode::classify_commands(&[enter.clone(), union]);
        let ids: Vec<u16> = classified
            .iter()
            .filter(|(_, found)| {
                matches!(
                    found,
                    CommandMatch::Gadgets(_) | CommandMatch::ChestOpening(_)
                )
            })
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(ids, [4469, 22_094], "each read under its own id");
        assert_eq!(crate::decode::changes_in(&classified), 0);
        let mut data = chest_data();
        let applied = crate::decode::apply_commands(&mut data, classified);
        assert!(applied.chests && !applied.any());
        assert!(chests_of(&data).get("seen").is_none());
        // Opened at the union's send time, with the drop.
        let opened = &chests_of(&data)["opened"][0];
        assert_eq!(opened[2], 5001);
        assert_eq!(opened[7], 1_796_000_099u64);
        assert_eq!(opened[8], 70_211_001);
        assert_eq!(opened[9], serde_json::json!([104_002, 3]));
    }
}
