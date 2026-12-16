// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! When a sync runs: a new key syncs every banner, a wish its own banner once
//! the official history should have it, an unfinished run carries on shortly.
//! Nothing polls.

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::wish::Banner;
use crate::wish::hub::BANNERS;

/// The official history takes in wishes once an hour: its record ids are
/// stamped six minutes past. Read soon after a wish, it does not have it.
const BATCH_AT: u64 = 6 * 60;
const HOUR: u64 = 60 * 60;

/// How long after a batch's stamp it is read, at least; and over how much
/// longer the reads are spread, so that everyone's do not come at once.
const BATCH_MARGIN: u64 = 5 * 60;
const BATCH_SPREAD: u64 = 10 * 60;

/// How long until the official history should have a wish made now: past the
/// next hourly batch, at a random moment.
pub fn until_history() -> Duration {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut random = [0; 2];
    let _ = getrandom::fill(&mut random);
    until_batch(now, u64::from(u16::from_le_bytes(random)) % BATCH_SPREAD)
}

/// From `now` (unix seconds) to `spread` seconds past the next batch's margin.
fn until_batch(now: u64, spread: u64) -> Duration {
    let into_hour = now % HOUR;
    let batch = if into_hour < BATCH_AT {
        BATCH_AT - into_hour
    } else {
        HOUR + BATCH_AT - into_hour
    };
    Duration::from_secs(batch + BATCH_MARGIN + spread)
}

/// The least time between two syncs of every banner: reopening the history
/// a few times in a row (each time with a new key) syncs once.
pub const MIN_RESYNC: Duration = Duration::from_secs(60);

/// How long after a run that stopped at its page cap the next one carries on.
pub const CONTINUE_DELAY: Duration = Duration::from_secs(30);

/// When each banner is next due.
#[derive(Debug, Default)]
pub struct Schedule {
    due: BTreeMap<Banner, Instant>,
    /// The banners wished on, apart from `due`: a sync before the history has
    /// the wish does not stand in for the one after.
    wished: BTreeMap<Banner, Wished>,
    /// When every banner was last taken for a run.
    last_full: Option<Instant>,
}

/// A banner whose newest wish the official history may not have yet.
#[derive(Clone, Copy, Debug)]
enum Wished {
    /// Read then, and once more an hour later if it has nothing new.
    Once(Instant),
    /// Being read, or read with nothing new to show so far.
    Reading,
    Again(Instant),
}

impl Wished {
    fn at(self) -> Option<Instant> {
        match self {
            Self::Once(at) | Self::Again(at) => Some(at),
            Self::Reading => None,
        }
    }
}

impl Schedule {
    /// A new key: every banner, now -- or once [`MIN_RESYNC`] has passed since
    /// the last such run.
    pub fn on_new_key(&mut self, now: Instant) {
        let at = match self.last_full {
            Some(last) if now < last + MIN_RESYNC => last + MIN_RESYNC,
            _ => now,
        };
        for banner in BANNERS {
            self.due.insert(banner, at);
        }
    }

    /// A wish: that banner (every one when unknown), `delay` from now
    /// ([`until_history`]).
    pub fn on_wish(&mut self, now: Instant, banner: Option<Banner>, delay: Duration) {
        let banners = match banner {
            Some(banner) => vec![banner],
            None => BANNERS.to_vec(),
        };
        for banner in banners {
            self.wished.insert(banner, Wished::Once(now + delay));
        }
    }

    /// A run of `banners` ended; `news` when the history had something the
    /// tracker did not. After a wish there should be: if not, its batch was
    /// late, and those banners are read once more an hour on.
    pub fn on_read(&mut self, now: Instant, banners: &[Banner], news: bool) {
        for banner in banners {
            if matches!(self.wished.get(banner), Some(Wished::Reading)) {
                if news {
                    self.wished.remove(banner);
                } else {
                    let at = now + Duration::from_secs(HOUR);
                    self.wished.insert(*banner, Wished::Again(at));
                }
            }
        }
    }

    /// Carry on with unfinished banners after [`CONTINUE_DELAY`], unless
    /// they are due sooner anyway.
    pub fn on_unfinished(&mut self, now: Instant, banners: &[Banner]) {
        for &banner in banners {
            let at = now + CONTINUE_DELAY;
            self.due
                .entry(banner)
                .and_modify(|due| *due = (*due).min(at))
                .or_insert(at);
        }
    }

    pub fn next_due(&self) -> Option<Instant> {
        let wished = self.wished.values().filter_map(|wished| wished.at());
        self.due.values().copied().chain(wished).min()
    }

    /// Take the banners due at `now`, in [`BANNERS`] order.
    pub fn take_due(&mut self, now: Instant) -> Vec<Banner> {
        let due: Vec<Banner> = BANNERS
            .into_iter()
            .filter(|banner| {
                let wished = self.wished.get(banner).and_then(|wished| wished.at());
                let due = self.due.get(banner).copied();
                due.into_iter().chain(wished).any(|at| at <= now)
            })
            .collect();
        for banner in &due {
            self.due.remove(banner);
            match self.wished.get(banner) {
                Some(Wished::Once(at)) if *at <= now => {
                    self.wished.insert(*banner, Wished::Reading);
                }
                Some(Wished::Again(at)) if *at <= now => {
                    self.wished.remove(banner);
                }
                _ => {}
            }
        }
        if due.len() == BANNERS.len() {
            self.last_full = Some(now);
        }
        due
    }

    pub fn clear(&mut self) {
        self.due.clear();
        self.wished.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_key_syncs_every_banner_now_but_not_twice_a_minute() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        schedule.on_new_key(now);
        assert_eq!(schedule.next_due(), Some(now));
        assert_eq!(schedule.take_due(now), BANNERS.to_vec());
        assert_eq!(schedule.next_due(), None);

        let soon = now + Duration::from_secs(10);
        schedule.on_new_key(soon);
        assert_eq!(schedule.take_due(soon), Vec::<Banner>::new());
        assert_eq!(schedule.next_due(), Some(now + MIN_RESYNC));
        assert_eq!(schedule.take_due(now + MIN_RESYNC), BANNERS.to_vec());
    }

    const DELAY: Duration = Duration::from_secs(40 * 60);
    const AN_HOUR: Duration = Duration::from_secs(HOUR);

    #[test]
    fn a_wish_is_read_after_the_next_hourly_batch() {
        let hour = 1_797_390_000;
        assert_eq!(hour % HOUR, 0);
        let minutes = |minute: u64, spread| until_batch(hour + minute * 60, spread).as_secs() / 60;
        assert_eq!(minutes(0, 0), 11);
        assert_eq!(minutes(5, 0), 6);
        assert_eq!(minutes(6, 0), 65, "that batch may have left without it");
        assert_eq!(minutes(38, 0), 33);
        assert_eq!(minutes(38, 9 * 60), 42);
        let real = until_history().as_secs();
        assert!((BATCH_MARGIN..HOUR + BATCH_MARGIN + BATCH_SPREAD).contains(&real));
    }

    #[test]
    fn a_wish_syncs_its_banner_after_the_last_wish() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        schedule.on_wish(now, Some(302), DELAY);
        let later = now + Duration::from_secs(5);
        schedule.on_wish(later, Some(302), DELAY);
        assert_eq!(schedule.next_due(), Some(later + DELAY));
        assert!(schedule.take_due(now + DELAY).is_empty());
        assert_eq!(schedule.take_due(later + DELAY), vec![302]);
        schedule.on_read(later + DELAY, &[302], true);
        assert_eq!(schedule.next_due(), None);
    }

    #[test]
    fn a_late_batch_is_read_once_more_an_hour_on() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        schedule.on_wish(now, Some(301), DELAY);
        let first = now + DELAY;
        assert_eq!(schedule.take_due(first), vec![301]);
        schedule.on_read(first, &[301], false);
        assert_eq!(schedule.next_due(), Some(first + AN_HOUR));
        assert_eq!(schedule.take_due(first + AN_HOUR), vec![301]);
        schedule.on_read(first + AN_HOUR, &[301], false);
        assert_eq!(schedule.next_due(), None, "never polls");
    }

    #[test]
    fn opening_the_history_before_the_batch_does_not_replace_the_read_after_it() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        schedule.on_wish(now, Some(301), DELAY);
        schedule.on_new_key(now);
        assert_eq!(schedule.take_due(now), BANNERS.to_vec());
        schedule.on_read(now, &BANNERS, false);
        assert_eq!(schedule.next_due(), Some(now + DELAY));
    }

    #[test]
    fn a_wish_on_an_unknown_banner_syncs_them_all() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        schedule.on_wish(now, None, DELAY);
        assert_eq!(schedule.take_due(now + DELAY), BANNERS.to_vec());
    }

    #[test]
    fn unfinished_banners_carry_on_shortly_without_postponing_a_sooner_run() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        let soon = Duration::from_secs(20);
        schedule.on_wish(now, Some(301), soon);
        schedule.on_unfinished(now, &[200]);
        assert_eq!(schedule.take_due(now + soon), vec![301]);
        assert_eq!(schedule.take_due(now + CONTINUE_DELAY), vec![200]);
    }
}
