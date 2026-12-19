// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! Teyvat.me's platform-free core, shared by the desktop app and the Android
//! app: the decode layer from captured frames to account data ([`decode`]),
//! the decoded account model ([`player_data`]), its GOOD export
//! ([`good`]), the live-sync deltas and policy ([`delta`], [`live`]), and the
//! capture recordings ([`pcapng`] writes them, [`recording`] reads them),
//! wish history from the game's own key ([`wish`]), and the tracker link's
//! presence heartbeat ([`link`]).
//!
//! Nothing here captures packets, draws UI or talks to the tracker; those
//! stay with each app (the wish history API is called through the app's own
//! HTTP client).

pub mod decode;
pub mod delta;
pub mod good;
pub mod handover;
pub mod link;
pub mod live;
pub mod pcapng;
pub mod player_data;
pub mod recording;
pub mod sharing;
pub mod verify;
pub mod wish;

/// The export format's display name, the one place both apps take it from
/// (the desktop's texts fill it in; Android's build reads this line into
/// `BuildConfig.FORMAT_NAME`, so keep it a plain one-line string literal).
///
/// Only ever shown to people: the name never goes into the file, which stays
/// GOOD (`"format": "GOOD"`) with Teyvat.me's optional `gi_*` keys beside it.
/// The file says which Leyline it is with [`LEYLINE_VERSION`].
pub const FORMAT_NAME: &str = "Leyline";

/// The Leyline version: every export and snapshot upload carries it as its
/// top-level `"leyline"` key (`good::Good::leyline`). GOOD readers skip it.
pub const LEYLINE_VERSION: u32 = 1;

/// A saved export's file name: `leyline-<date>.json`, `date` as the caller
/// formats it.
pub fn export_file_name(date: impl std::fmt::Display) -> String {
    format!("{}-{date}.json", FORMAT_NAME.to_ascii_lowercase())
}

/// How an automatic export's date is written in its name. A file saved by
/// hand has no seconds ([`stale_auto_exports`] tells the two apart by it).
pub const AUTO_EXPORT_DATE: &str = "%Y-%m-%d_%H-%M-%S";

/// Of a folder's file `names`, the automatic exports older than `keep_days`
/// at `now`, by the date in the name (a copied or synced file's own time says
/// nothing). Never the newest one, however old, and never a file this app did
/// not name itself: a hand save, a renamed copy, anything else in the folder.
pub fn stale_auto_exports<'a>(
    names: impl IntoIterator<Item = &'a str>,
    now: chrono::NaiveDateTime,
    keep_days: u32,
) -> Vec<&'a str> {
    let prefix = format!("{}-", FORMAT_NAME.to_ascii_lowercase());
    let mut exports: Vec<(chrono::NaiveDateTime, &str)> = names
        .into_iter()
        .filter_map(|name| {
            let date = name.strip_prefix(&prefix)?.strip_suffix(".json")?;
            let at = chrono::NaiveDateTime::parse_from_str(date, AUTO_EXPORT_DATE).ok()?;
            // Exactly as this app writes it: the parser also takes "2026-1-2".
            (at.format(AUTO_EXPORT_DATE).to_string() == date).then_some((at, name))
        })
        .collect();
    exports.sort_unstable();
    exports.pop();
    let Some(oldest_kept) = now.checked_sub_days(chrono::Days::new(u64::from(keep_days))) else {
        return Vec::new();
    };
    exports
        .into_iter()
        .filter(|(at, _)| *at < oldest_kept)
        .map(|(_, name)| name)
        .collect()
}

#[cfg(test)]
mod stale_auto_exports_tests {
    use super::{AUTO_EXPORT_DATE, export_file_name, stale_auto_exports};

    fn at(text: &str) -> chrono::NaiveDateTime {
        chrono::NaiveDateTime::parse_from_str(text, AUTO_EXPORT_DATE).unwrap()
    }

    #[test]
    fn only_old_automatic_exports_go() {
        let now = at("2026-12-20_12-00-00");
        let names = [
            "leyline-2026-12-20_11-59-00.json",
            "leyline-2026-12-13_12-00-00.json", // exactly 7 days: kept
            "leyline-2026-12-13_11-59-59.json",
            "leyline-2026-11-01_08-00-00.json",
            // Saved by hand, renamed, copied, or not ours.
            "leyline-2026-11-01_08-00.json",
            "leyline-2026-11-01_08-00-00 (2).json",
            "leyline-2026-11-1_08-00-00.json",
            "leyline-2026-11-01_08-00-00.json.bak",
            "before 7.3 leyline-2026-11-01_08-00-00.json",
            "good-2026-11-01_08-00-00.json",
            "notes.json",
        ];
        assert_eq!(
            stale_auto_exports(names, now, 7),
            [
                "leyline-2026-11-01_08-00-00.json",
                "leyline-2026-12-13_11-59-59.json"
            ]
        );
    }

    #[test]
    fn the_newest_stays_however_old() {
        let now = at("2027-06-01_00-00-00");
        let names = [
            "leyline-2026-01-01_00-00-00.json",
            "leyline-2026-01-02_00-00-00.json",
        ];
        assert_eq!(
            stale_auto_exports(names, now, 1),
            ["leyline-2026-01-01_00-00-00.json"]
        );
        assert!(stale_auto_exports([names[1]], now, 1).is_empty());
        assert!(stale_auto_exports([], now, 1).is_empty());
    }

    #[test]
    fn the_name_written_is_the_name_recognised() {
        let now = at("2026-12-20_12-00-00");
        let name = export_file_name(now.format(AUTO_EXPORT_DATE));
        let later = at("2027-01-20_12-00-00");
        let newer = export_file_name(later.format(AUTO_EXPORT_DATE));
        assert_eq!(
            stale_auto_exports([name.as_str(), newer.as_str()], later, 7),
            [name.as_str()]
        );
    }
}
