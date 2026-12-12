// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! Which parts of the export go to the tracker.
//!
//! Every upload (a snapshot, the live journal's base, every live batch) is
//! made from one export; [`Sharing::strip`] takes the parts the user
//! switched off out of that export before it is keyed, hashed or sent, so a
//! part that is off never leaves the device: not in a snapshot, and not in
//! a batch (the delta is computed from the stripped export, so no path under
//! an off part exists).
//!
//! The upload names what is off in `gi_off` (contract with the tracker,
//! agreed 2026-11-18): the [`Part::name`]s, in [`Part::ALL`]'s order, `[]`
//! when everything is shared; absent from an older build. An off GOOD
//! section's key is left out of the upload, never sent empty
//! ([`crate::good::Good::upload_json`]), so "off" is never read as "the
//! account has none". Files saved to a folder are not uploads: they never
//! carry `gi_off` and follow the Export page's own filters.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::good::Good;

/// One switch. The order is the contract's (`gi_off` lists names in it)
/// and the settings page's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Part {
    /// GOOD's `characters`, and with it `gi_characters` (friendship, when
    /// obtained, character EXP): one switch for all of a character.
    Characters,
    Weapons,
    Artifacts,
    Materials,
    /// `gi_player`: nickname, signature, birthday, name card, picture.
    Profile,
    /// `gi_player`: UID, AR, World Level, resin and the rest; with it,
    /// `gi_tasks.resin`, `gi_tasks.resinSpent` and the bag's
    /// `materials.OriginalResin`.
    Numbers,
    /// `gi_achievements`, `gi_achievement_times`, `gi_achievement_progress`,
    /// `gi_achievement_counts`.
    Achievements,
    Anecdotes,
    Tasks,
    Endgame,
    Exploration,
    Collections,
    Wardrobe,
    /// `gi_teapot`; with it, `gi_tasks.realm` and the bag's
    /// `materials.RealmCurrency`.
    Teapot,
    Events,
    Miliastra,
    /// `gi_chests`: the chests seen and opened, with where they are.
    /// Tracker uploads only, never in a saved file. As
    /// [`CHESTS_DEFAULT_ON`] until the user picks; the presets leave it as
    /// it is.
    Chests,
    /// `gi_objects`: the world objects seen (Seelie courts, monuments,
    /// torch puzzles, hourglasses, challenges, rock and sand piles), where,
    /// and their state. Tracker uploads only, never in a saved file. On
    /// until switched off; like the chests, the presets leave it as it is.
    Objects,
}

/// Whether the chests switch ([`Part::Chests`]) is on for an install that
/// never touched it, new or existing (the user's call, 2026-11-30: on; the
/// chests go only to tracker uploads).
pub const CHESTS_DEFAULT_ON: bool = true;

/// The saved setting's word for "the user switched the chests on", kept
/// while [`CHESTS_DEFAULT_ON`] is false (with a default of on, on is not
/// saved). Only in saved settings and the Android hand-over, never in
/// `gi_off`; an older build skips it like any name it does not know.
pub const CHESTS_ON: &str = "+gi_chests";

/// The saved setting's word for "the user switched the chests off", kept
/// while [`CHESTS_DEFAULT_ON`] is true. Never in `gi_off`.
pub const CHESTS_OFF: &str = "-gi_chests";

impl Part {
    pub const ALL: [Part; 18] = [
        Part::Characters,
        Part::Weapons,
        Part::Artifacts,
        Part::Materials,
        Part::Profile,
        Part::Numbers,
        Part::Achievements,
        Part::Anecdotes,
        Part::Tasks,
        Part::Endgame,
        Part::Exploration,
        Part::Collections,
        Part::Wardrobe,
        Part::Teapot,
        Part::Events,
        Part::Miliastra,
        Part::Chests,
        Part::Objects,
    ];

    /// The four Genshin Optimizer sections ("Builds only" keeps these and
    /// the account numbers).
    pub const BUILDS: [Part; 4] = [
        Part::Characters,
        Part::Weapons,
        Part::Artifacts,
        Part::Materials,
    ];

    /// The name in `gi_off` (contract: never renamed, only appended).
    pub fn name(self) -> &'static str {
        match self {
            Part::Characters => "characters",
            Part::Weapons => "weapons",
            Part::Artifacts => "artifacts",
            Part::Materials => "materials",
            Part::Profile => "gi_player.profile",
            Part::Numbers => "gi_player.numbers",
            Part::Achievements => "gi_achievements",
            Part::Anecdotes => "gi_anecdotes",
            Part::Tasks => "gi_tasks",
            Part::Endgame => "gi_endgame",
            Part::Exploration => "gi_exploration",
            Part::Collections => "gi_collections",
            Part::Wardrobe => "gi_wardrobe",
            Part::Teapot => "gi_teapot",
            Part::Events => "gi_events",
            Part::Miliastra => "gi_miliastra",
            Part::Chests => "gi_chests",
            Part::Objects => "gi_objects",
        }
    }

    pub fn from_name(name: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|part| part.name() == name)
    }
}

/// The parts switched off (the saved setting). Everything is shared until
/// something is switched off, which is what uploads always did; the chests
/// start as [`CHESTS_DEFAULT_ON`].
///
/// Saved as the parts' [`Part::name`]s, the contract's own strings, and read
/// leniently: a name this build does not know (one a newer build added, or
/// a part that was folded into another) is skipped, so a settings file
/// never fails to load over it. The chests switch is saved only as the
/// user's choice against the default ([`CHESTS_OFF`] or [`CHESTS_ON`]); a
/// bare `gi_chests` in a saved list is ignored: builds of this branch
/// before the default was decided wrote it for everyone who had not
/// switched the chests on, touched or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartsOff(BTreeSet<Part>);

/// A fresh install: everything shared, the chests as [`CHESTS_DEFAULT_ON`].
impl Default for PartsOff {
    fn default() -> Self {
        Self::from_names([])
    }
}

impl Serialize for PartsOff {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let chests = match (CHESTS_DEFAULT_ON, self.is_shared(Part::Chests)) {
            (true, false) => Some(CHESTS_OFF),
            (false, true) => Some(CHESTS_ON),
            _ => None,
        };
        serializer.collect_seq(
            self.off()
                .filter(|part| *part != Part::Chests)
                .map(Part::name)
                .chain(chests),
        )
    }
}

impl<'de> Deserialize<'de> for PartsOff {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(deserializer)?;
        let chests = Part::Chests.name();
        Ok(Self::from_names(
            names
                .iter()
                .map(String::as_str)
                .filter(|name| *name != chests),
        ))
    }
}

impl PartsOff {
    pub fn is_off(&self, part: Part) -> bool {
        self.0.contains(&part)
    }

    pub fn is_shared(&self, part: Part) -> bool {
        !self.is_off(part)
    }

    pub fn set_shared(&mut self, part: Part, shared: bool) {
        if shared {
            self.0.remove(&part);
        } else {
            self.0.insert(part);
        }
    }

    /// How many of the parts are shared.
    pub fn shared_count(&self) -> usize {
        Part::ALL.len() - self.0.len()
    }

    pub fn all_shared(&self) -> bool {
        self.0.is_empty()
    }

    /// The parts that are off, in the contract's order.
    pub fn off(&self) -> impl Iterator<Item = Part> + '_ {
        self.0.iter().copied()
    }

    /// The "Builds only" preset: the four build sections and the account
    /// numbers, nothing else.
    pub fn builds_only() -> Self {
        Self(
            Part::ALL
                .into_iter()
                .filter(|part| !Part::BUILDS.contains(part) && *part != Part::Numbers)
                .collect(),
        )
    }

    /// `gi_off`'s value.
    pub fn names(&self) -> Vec<String> {
        self.off().map(|part| part.name().to_string()).collect()
    }

    /// From `gi_off`-style names; a name this build does not know is
    /// skipped (the Android app hands its setting over this way). The
    /// chests are off when the names hold `gi_chests` or [`CHESTS_OFF`], on
    /// when they hold [`CHESTS_ON`] (off wins), else as
    /// [`CHESTS_DEFAULT_ON`].
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let (mut on, mut chests_off) = (false, false);
        let mut off: BTreeSet<Part> = names
            .into_iter()
            .filter_map(|name| {
                on |= name == CHESTS_ON;
                chests_off |= name == CHESTS_OFF;
                Part::from_name(name)
            })
            .collect();
        if chests_off || (!CHESTS_DEFAULT_ON && !on) {
            off.insert(Part::Chests);
        }
        Self(off)
    }

    /// The switches the presets read and set: all but the chests and the
    /// world objects, which no preset changes (they stay as the user left
    /// them).
    pub fn preset_parts(&self) -> Self {
        let mut parts = self.clone();
        parts.0.remove(&Part::Chests);
        parts.0.remove(&Part::Objects);
        parts
    }

    /// `self` with the chests and world objects switches as `current` has
    /// them: what picking a preset leaves.
    pub fn keeping_chests_of(mut self, current: &PartsOff) -> Self {
        self.set_shared(Part::Chests, current.is_shared(Part::Chests));
        self.set_shared(Part::Objects, current.is_shared(Part::Objects));
        self
    }
}

/// The bag's copy of the resin count: off with [`Part::Numbers`].
const RESIN_MATERIAL: &str = "OriginalResin";
/// The bag's copy of the realm currency: off with [`Part::Teapot`].
const REALM_CURRENCY_MATERIAL: &str = "RealmCurrency";

/// What an upload leaves out, and whether the UID must go regardless.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sharing {
    pub off: PartsOff,
    /// Uploads are routed to an account by the file's UID (signed in with
    /// "Auto (by UID)", or a user import key): the UID goes even with the
    /// account numbers off, or the upload could not be placed. With one
    /// chosen account it stays home with the rest.
    pub routes_by_uid: bool,
}

/// Everything shared, and the UID kept: what uploads did before the switches.
impl Default for Sharing {
    fn default() -> Self {
        Self {
            off: PartsOff::default(),
            routes_by_uid: true,
        }
    }
}

impl Sharing {
    /// Take the parts that are off out of `good`, and say so in `gi_off`.
    /// Only for an export on its way to the tracker.
    pub fn strip(&self, good: &mut Good) {
        let off = |part| self.off.is_off(part);
        if off(Part::Characters) {
            good.characters.clear();
            good.gi_characters = None;
        }
        if off(Part::Weapons) {
            good.weapons.clear();
        }
        if off(Part::Artifacts) {
            good.artifacts.clear();
        }
        if off(Part::Materials) {
            good.materials.clear();
        }
        // The bag carries a copy of two counts that belong to other
        // switches (the user's call, 2026-11-19): they leave with those.
        if off(Part::Numbers) {
            good.materials.remove(RESIN_MATERIAL);
        }
        if off(Part::Teapot) {
            good.materials.remove(REALM_CURRENCY_MATERIAL);
        }
        if let Some(player) = &mut good.gi_player {
            if off(Part::Profile) {
                player.nickname = None;
                player.signature = None;
                player.birthday = None;
                player.name_card = None;
                player.profile_picture = None;
            }
            if off(Part::Numbers) {
                let uid = player.uid.filter(|_| self.routes_by_uid);
                let profile = std::mem::take(player);
                *player = crate::good::GiPlayer {
                    uid,
                    nickname: profile.nickname,
                    signature: profile.signature,
                    birthday: profile.birthday,
                    name_card: profile.name_card,
                    profile_picture: profile.profile_picture,
                    ..Default::default()
                };
            }
            if *player == crate::good::GiPlayer::default() {
                good.gi_player = None;
            }
        }
        if off(Part::Achievements) {
            good.gi_achievements = None;
            good.gi_achievement_times = None;
            good.gi_achievement_progress = None;
            good.gi_achievement_counts = None;
        }
        if off(Part::Anecdotes) {
            good.gi_anecdotes = None;
        }
        if off(Part::Tasks) {
            good.gi_tasks = None;
        }
        if let Some(tasks) = &mut good.gi_tasks {
            if off(Part::Numbers) {
                tasks.resin = None;
                tasks.resin_spent = None;
            }
            if off(Part::Teapot) {
                tasks.realm = None;
            }
        }
        if off(Part::Endgame) {
            good.gi_endgame = None;
        }
        if off(Part::Exploration) {
            good.gi_exploration = None;
        }
        if off(Part::Collections) {
            good.gi_collections = None;
        }
        if off(Part::Wardrobe) {
            good.gi_wardrobe = None;
        }
        if off(Part::Teapot) {
            good.gi_teapot = None;
        }
        if off(Part::Events) {
            good.gi_events = None;
        }
        if off(Part::Miliastra) {
            good.gi_miliastra = None;
        }
        if off(Part::Chests) {
            good.gi_chests = None;
        }
        if off(Part::Objects) {
            good.gi_objects = None;
        }
        good.gi_off = Some(self.off.names());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_the_contracts_in_its_order() {
        let names: Vec<_> = Part::ALL.iter().map(|part| part.name()).collect();
        assert_eq!(
            names,
            [
                "characters",
                "weapons",
                "artifacts",
                "materials",
                "gi_player.profile",
                "gi_player.numbers",
                "gi_achievements",
                "gi_anecdotes",
                "gi_tasks",
                "gi_endgame",
                "gi_exploration",
                "gi_collections",
                "gi_wardrobe",
                "gi_teapot",
                "gi_events",
                "gi_miliastra",
                "gi_chests",
                "gi_objects",
            ]
        );
        for part in Part::ALL {
            assert_eq!(Part::from_name(part.name()), Some(part));
        }
        // Friendship and EXP go with the characters (the user's call,
        // 2026-11-19): there is no switch, and no name, of their own.
        assert_eq!(Part::from_name("gi_characters"), None);
        assert_eq!(Part::from_name("gi_future"), None);
        // The enum's order is the list's (`gi_off` is written sorted by it).
        let mut sorted = Part::ALL;
        sorted.sort();
        assert_eq!(sorted, Part::ALL);
    }

    #[test]
    fn everything_is_shared_until_something_is_switched_off() {
        let mut off = all_shared();
        assert!(off.all_shared());
        assert_eq!(off.shared_count(), 18);
        assert!(off.names().is_empty());
        off.set_shared(Part::Teapot, false);
        off.set_shared(Part::Profile, false);
        assert_eq!(off.shared_count(), 16);
        // In the contract's order, whatever order they were switched in.
        assert_eq!(off.names(), ["gi_player.profile", "gi_teapot"]);
        off.set_shared(Part::Teapot, true);
        assert_eq!(off.names(), ["gi_player.profile"]);
        // The saved form reads back, and unknown names are skipped.
        let saved = serde_json::to_string(&off).unwrap();
        assert_eq!(serde_json::from_str::<PartsOff>(&saved).unwrap(), off);
        // A part this build does not have (the extras switch a develop
        // build once saved) is dropped, not an error.
        assert_eq!(
            serde_json::from_str::<PartsOff>(
                r#"["gi_characters","gi_player.profile","gi_new","+gi_chests"]"#
            )
            .unwrap(),
            off
        );
        assert_eq!(
            PartsOff::from_names(["gi_teapot", "gi_future", "weapons", CHESTS_ON]).names(),
            ["weapons", "gi_teapot"]
        );
    }

    /// Everything shared, the chests too.
    fn all_shared() -> PartsOff {
        PartsOff::from_names([CHESTS_ON])
    }

    #[test]
    fn the_chests_start_on_and_only_a_users_choice_is_saved() {
        const { assert!(CHESTS_DEFAULT_ON) };
        // A new install, a setting saved before the chests existed (with
        // parts off, and with none), and one saved by this branch's builds
        // from before the default was decided, which wrote `gi_chests` for
        // everyone who had not switched them on: the chests are on.
        for off in [
            PartsOff::default(),
            serde_json::from_str::<PartsOff>(r#"[]"#).unwrap(),
            serde_json::from_str::<PartsOff>(r#"["gi_teapot"]"#).unwrap(),
            serde_json::from_str::<PartsOff>(r#"["gi_chests"]"#).unwrap(),
            serde_json::from_str::<PartsOff>(r#"["gi_teapot","gi_chests"]"#).unwrap(),
            serde_json::from_str::<PartsOff>(r#"["+gi_chests"]"#).unwrap(),
            PartsOff::from_names([]),
        ] {
            assert!(off.is_shared(Part::Chests), "{off:?}");
        }
        assert!(PartsOff::default().names().is_empty());
        assert_eq!(serde_json::to_string(&PartsOff::default()).unwrap(), "[]");
        // Switched off: the saved form says so with its own word (never in
        // gi_off, where the name is), and reads back off.
        let mut off = PartsOff::default();
        off.set_shared(Part::Chests, false);
        assert_eq!(off.names(), ["gi_chests"]);
        let saved = serde_json::to_string(&off).unwrap();
        assert_eq!(saved, r#"["-gi_chests"]"#);
        assert_eq!(serde_json::from_str::<PartsOff>(&saved).unwrap(), off);
        // Switched on again: nothing saved for it.
        off.set_shared(Part::Chests, true);
        assert_eq!(serde_json::to_string(&off).unwrap(), "[]");
        // gi_off-style names (the Android hand-over, the replay's switch):
        // the name is off, the word for off too; off wins over on.
        assert!(PartsOff::from_names(["gi_chests"]).is_off(Part::Chests));
        assert!(PartsOff::from_names([CHESTS_OFF]).is_off(Part::Chests));
        assert!(PartsOff::from_names([CHESTS_OFF, CHESTS_ON]).is_off(Part::Chests));
        assert!(PartsOff::from_names(["gi_teapot"]).is_shared(Part::Chests));
    }

    #[test]
    fn the_presets_leave_the_chests_alone() {
        let mut on = all_shared();
        on.set_shared(Part::Teapot, false);
        // What the presets read: the rest of the switches.
        assert_eq!(on.preset_parts().names(), ["gi_teapot"]);
        assert_eq!(PartsOff::default().preset_parts(), all_shared());
        // What picking one leaves: the chests as they were.
        let builds = PartsOff::builds_only().keeping_chests_of(&on);
        assert!(builds.is_shared(Part::Chests));
        assert_eq!(
            builds.preset_parts(),
            PartsOff::builds_only().preset_parts()
        );
        // The world objects too: on until switched off, whatever preset.
        assert!(builds.is_shared(Part::Objects));
        assert!(
            serde_json::from_str::<PartsOff>(r#"["gi_teapot"]"#)
                .unwrap()
                .is_shared(Part::Objects)
        );
        let mut chests_off = PartsOff::default();
        chests_off.set_shared(Part::Chests, false);
        chests_off.set_shared(Part::Objects, false);
        assert_eq!(
            serde_json::to_string(&chests_off).unwrap(),
            r#"["gi_objects","-gi_chests"]"#
        );
        let everything = all_shared().keeping_chests_of(&chests_off);
        assert!(everything.is_off(Part::Chests));
        assert!(everything.is_off(Part::Objects));
        assert_eq!(everything.preset_parts(), all_shared());
    }

    #[test]
    fn builds_only_keeps_the_builds_and_the_account_numbers() {
        let off = PartsOff::builds_only();
        for part in Part::ALL {
            let kept = Part::BUILDS.contains(&part) || part == Part::Numbers;
            assert_eq!(off.is_shared(part), kept, "{part:?}");
        }
        assert_eq!(off.shared_count(), 5);
    }

    use crate::good::tests::full_good;

    fn upload(sharing: &Sharing) -> serde_json::Value {
        let mut good = full_good();
        sharing.strip(&mut good);
        serde_json::from_str(&good.upload_json().unwrap()).unwrap()
    }

    fn sharing(off: &[Part], routes_by_uid: bool) -> Sharing {
        let mut parts = all_shared();
        for part in off {
            parts.set_shared(*part, false);
        }
        Sharing {
            off: parts,
            routes_by_uid,
        }
    }

    /// The top-level keys each part owns in the upload.
    fn keys(part: Part) -> &'static [&'static str] {
        match part {
            Part::Characters => &["characters", "gi_characters"],
            Part::Weapons => &["weapons"],
            Part::Artifacts => &["artifacts"],
            Part::Materials => &["materials"],
            Part::Profile | Part::Numbers => &[],
            Part::Achievements => &[
                "gi_achievements",
                "gi_achievement_times",
                "gi_achievement_progress",
                "gi_achievement_counts",
            ],
            Part::Anecdotes => &["gi_anecdotes"],
            Part::Tasks => &["gi_tasks"],
            Part::Endgame => &["gi_endgame"],
            Part::Exploration => &["gi_exploration"],
            Part::Collections => &["gi_collections"],
            Part::Wardrobe => &["gi_wardrobe"],
            Part::Teapot => &["gi_teapot"],
            Part::Events => &["gi_events"],
            Part::Miliastra => &["gi_miliastra"],
            Part::Chests => &["gi_chests"],
            Part::Objects => &["gi_objects"],
        }
    }

    #[test]
    fn with_everything_shared_the_upload_is_the_export_plus_an_empty_list() {
        let full = serde_json::to_value(full_good()).unwrap();
        let mut sent = upload(&sharing(&[], true));
        assert_eq!(sent["gi_off"], serde_json::json!([]));
        sent.as_object_mut().unwrap().remove("gi_off");
        assert_eq!(sent, full);
        // The fixture has every part, or the tests below prove nothing.
        for part in Part::ALL {
            for key in keys(part) {
                assert!(full.get(key).is_some(), "the fixture lacks {key}");
            }
        }
    }

    #[test]
    fn an_off_part_never_reaches_the_upload() {
        let full = serde_json::to_value(full_good()).unwrap();
        for part in Part::ALL {
            let sent = upload(&sharing(&[part], true));
            assert_eq!(sent["gi_off"], serde_json::json!([part.name()]));
            for key in keys(part) {
                // Left out, not sent empty.
                assert!(sent.get(key).is_none(), "{part:?} off still sends {key}");
            }
            // Every other part's keys are untouched (the two halves of
            // gi_player and the tasks they reach into are checked below).
            for other in Part::ALL {
                if other == part {
                    continue;
                }
                for key in keys(other) {
                    if matches!(*key, "gi_tasks" | "materials")
                        && matches!(part, Part::Numbers | Part::Teapot)
                    {
                        continue;
                    }
                    assert_eq!(sent[*key], full[*key], "{part:?} off changed {key}");
                }
            }
        }
    }

    #[test]
    fn the_profile_and_the_numbers_are_two_halves_of_gi_player() {
        let full = serde_json::to_value(full_good()).unwrap();
        let profile = [
            "nickname",
            "signature",
            "birthday",
            "nameCard",
            "profilePicture",
        ];
        let numbers = [
            "uid",
            "ar",
            "arExp",
            "wl",
            "wlLimit",
            "resin",
            "storyKeys",
            "maxStamina",
            "gameData",
        ];
        for key in profile.iter().chain(&numbers) {
            assert!(
                full["gi_player"].get(key).is_some(),
                "the fixture lacks gi_player.{key}"
            );
        }

        let sent = upload(&sharing(&[Part::Profile], true));
        for key in profile {
            assert!(sent["gi_player"].get(key).is_none(), "{key}");
        }
        for key in numbers {
            assert_eq!(sent["gi_player"][key], full["gi_player"][key]);
        }

        // The numbers off while uploads go by UID: the UID alone still goes.
        let sent = upload(&sharing(&[Part::Numbers], true));
        for key in profile {
            assert_eq!(sent["gi_player"][key], full["gi_player"][key]);
        }
        for key in &numbers[1..] {
            assert!(sent["gi_player"].get(key).is_none(), "{key}");
        }
        assert_eq!(sent["gi_player"]["uid"], full["gi_player"]["uid"]);
        let sent = upload(&sharing(&[Part::Profile, Part::Numbers], true));
        assert_eq!(
            sent["gi_player"],
            serde_json::json!({ "uid": full["gi_player"]["uid"] })
        );

        // To one chosen account the UID stays home too, and with both
        // halves off nothing of gi_player is left to send.
        let sent = upload(&sharing(&[Part::Numbers], false));
        assert!(sent["gi_player"].get("uid").is_none());
        let sent = upload(&sharing(&[Part::Profile, Part::Numbers], false));
        assert!(sent.get("gi_player").is_none());
    }

    #[test]
    fn resin_goes_with_the_numbers_and_the_realm_currency_with_the_pot() {
        let full = serde_json::to_value(full_good()).unwrap();
        for key in ["resin", "realm", "wishPath", "commissions"] {
            assert!(
                full["gi_tasks"].get(key).is_some(),
                "the fixture lacks gi_tasks.{key}"
            );
        }
        let sent = upload(&sharing(&[Part::Numbers], true));
        assert!(sent["gi_tasks"].get("resin").is_none());
        assert!(sent["gi_tasks"].get("resinSpent").is_none());
        assert_eq!(sent["gi_tasks"]["realm"], full["gi_tasks"]["realm"]);
        // The bag's copy of each count leaves with it: the key is left
        // out, never sent as 0, and the rest of the bag is untouched.
        assert!(sent["materials"].get("OriginalResin").is_none());
        assert_eq!(sent["materials"]["RealmCurrency"], 2_400);
        assert_eq!(sent["materials"]["ChilledMeat"], 12);

        let sent = upload(&sharing(&[Part::Teapot], true));
        assert!(sent["gi_tasks"].get("realm").is_none());
        assert_eq!(sent["gi_tasks"]["resin"], full["gi_tasks"]["resin"]);
        assert!(sent["materials"].get("RealmCurrency").is_none());
        assert_eq!(sent["materials"]["OriginalResin"], 124);
        assert_eq!(sent["materials"]["ChilledMeat"], 12);
        // The Epitomized Path stays with the planner tasks.
        assert_eq!(sent["gi_tasks"]["wishPath"], full["gi_tasks"]["wishPath"]);
        assert_eq!(
            sent["gi_tasks"]["commissions"],
            full["gi_tasks"]["commissions"]
        );
    }

    #[test]
    fn a_file_never_carries_the_list_and_always_has_its_sections() {
        // Not stripped: a file saved to a folder.
        let file = serde_json::to_value(full_good()).unwrap();
        assert!(file.get("gi_off").is_none());
        // An upload with a section off does not leak into what is
        // serialised next (a file, a parse and re-serialise).
        let mut good = full_good();
        sharing(&[Part::Characters, Part::Materials], true).strip(&mut good);
        let sent: serde_json::Value = serde_json::from_str(&good.upload_json().unwrap()).unwrap();
        assert!(sent.get("characters").is_none() && sent.get("materials").is_none());
        assert!(sent.get("weapons").is_some() && sent.get("artifacts").is_some());
        let plain = serde_json::to_value(full_good()).unwrap();
        assert!(plain.get("characters").is_some() && plain.get("materials").is_some());
        // An upload without the keys reads back (the manual upload parses
        // what it was handed).
        let back: Good = serde_json::from_value(sent).unwrap();
        assert!(back.characters.is_empty());
        // With no GOOD section off the upload is the plain serialisation.
        let mut good = full_good();
        sharing(&[Part::Endgame], true).strip(&mut good);
        assert_eq!(
            good.upload_json().unwrap(),
            serde_json::to_string(&good).unwrap()
        );
    }

    /// The live journal's root paths each part owns (`delta.rs` keys some
    /// parts under names of its own).
    fn roots(part: Part) -> &'static [&'static str] {
        match part {
            Part::Characters => &["characters", "gi_characters"],
            Part::Weapons => &["weapons"],
            Part::Artifacts => &["artifacts"],
            Part::Materials => &["materials"],
            Part::Achievements => &["achievements"],
            Part::Anecdotes => &["anecdotes", "gi_anecdotes"],
            Part::Tasks => &["gi_tasks"],
            Part::Wardrobe => &["gi_wardrobe"],
            _ => &[],
        }
    }

    #[test]
    fn no_live_path_exists_under_an_off_part() {
        use crate::delta::Keyed;
        let paths = |sharing: &Sharing| {
            let mut good = full_good();
            sharing.strip(&mut good);
            Keyed::of(&good, |_| None)
                .entries
                .into_keys()
                .collect::<BTreeSet<_>>()
        };
        let under = |paths: &BTreeSet<crate::delta::Path>, root: &str| {
            paths
                .iter()
                .any(|path| path.first().is_some_and(|p| p == root))
        };
        let all = paths(&Sharing::default());
        // Every root the journal has belongs to a part here (or is
        // gi_player, checked below): a new one must be given a switch.
        let known: BTreeSet<&str> = Part::ALL
            .iter()
            .flat_map(|part| roots(*part).iter().copied())
            .chain(["gi_player"])
            .collect();
        for path in &all {
            let root = path.first().map(String::as_str).unwrap_or_default();
            assert!(
                known.contains(root),
                "no switch covers the journal's {root}"
            );
        }
        for part in Part::ALL {
            let sent = paths(&sharing(&[part], true));
            // Nothing is added by switching a part off.
            assert!(sent.is_subset(&all), "{part:?}");
            for root in roots(part) {
                assert!(under(&all, root), "nothing is keyed under {root}");
                assert!(!under(&sent, root), "{part:?} off still journals {root}");
            }
        }
        // gi_player is two parts: each half's fields leave with it.
        let field = |paths: &BTreeSet<crate::delta::Path>, name: &str| {
            paths.iter().any(|path| {
                path.first().is_some_and(|p| p == "gi_player")
                    && path.get(1).is_some_and(|p| p == name)
            })
        };
        assert!(field(&all, "nickname") && field(&all, "ar"));
        let sent = paths(&sharing(&[Part::Profile], true));
        assert!(!field(&sent, "nickname") && field(&sent, "ar"));
        let sent = paths(&sharing(&[Part::Numbers], true));
        assert!(field(&sent, "nickname") && !field(&sent, "ar") && !field(&sent, "resin"));
        // Resin and the realm currency leave gi_tasks with their parts.
        let task = |paths: &BTreeSet<crate::delta::Path>, name: &str| {
            paths.iter().any(|path| {
                path.first().is_some_and(|p| p == "gi_tasks")
                    && path.get(1).is_some_and(|p| p == name)
            })
        };
        assert!(task(&all, "resin") && task(&all, "realm"));
        assert!(!task(&paths(&sharing(&[Part::Numbers], true)), "resin"));
        assert!(!task(&paths(&sharing(&[Part::Teapot], true)), "realm"));
        // So do their copies in the bag, and nothing else of it.
        let material = |paths: &BTreeSet<crate::delta::Path>, name: &str| {
            paths.iter().any(|path| {
                path.first().is_some_and(|p| p == "materials")
                    && path.get(1).is_some_and(|p| p == name)
            })
        };
        assert!(material(&all, "OriginalResin") && material(&all, "RealmCurrency"));
        let sent = paths(&sharing(&[Part::Numbers], true));
        assert!(!material(&sent, "OriginalResin") && material(&sent, "RealmCurrency"));
        assert!(material(&sent, "ChilledMeat"));
        let sent = paths(&sharing(&[Part::Teapot], true));
        assert!(material(&sent, "OriginalResin") && !material(&sent, "RealmCurrency"));
    }
}
