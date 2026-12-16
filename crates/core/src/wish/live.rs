// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! Live wishes: each wish goes to the tracker (`POST /wishes/live`) as the
//! game's own reply told it, seconds after it was made. The official history
//! shows a wish up to an hour later and never says whether it was Capturing
//! Radiance; the reply says both. The official history stays the record: the
//! tracker replaces a live wish with it, so one that cannot be read or sent
//! is simply left to it.
//!
//! [`LiveWishes`] holds what is not sent yet, for one login only: in memory,
//! under that login's UID, gone with the next login. [`send`] sends it, over
//! what each app brings ([`LiveSender`]).

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use teyvatme_game_data::{AnimeGameData, radiance_field};
use teyvatme_protocol::GachaWish;
use tokio::sync::Notify;

use super::sync::error_code;
use crate::player_data::dotted_version;

/// The most wishes held unsent, and sent in one request.
pub const MAX_WAITING: usize = 200;

/// The least time between two sends: the tracker takes 20 a minute.
pub const SEND_EVERY: Duration = Duration::from_secs(5);

/// How long until a send the app does not allow now (signed out, sending
/// wishes off, a tracker without the route) is looked at again.
const RECHECK: Duration = Duration::from_secs(60);

/// The wait after a failed send, doubling up to [`MAX_RETRY`].
const FIRST_RETRY: Duration = Duration::from_secs(15);
const MAX_RETRY: Duration = Duration::from_secs(10 * 60);

/// The banners whose 5-star can come by Capturing Radiance.
const RADIANCE_BANNERS: [u32; 2] = [301, 400];

/// One wish as the route takes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LiveWish {
    /// The reply's send time, unix seconds (the server's clock).
    time: u64,
    gacha_type: u32,
    /// Avatar and weapon ids, as the official history numbers them, in the
    /// reply's order.
    items: Vec<u32>,
    /// Absent unless this game version's flag is known ([`radiance_field`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    radiance: Option<bool>,
}

impl LiveWish {
    /// One made-up wish, for the apps' tests.
    #[doc(hidden)]
    pub fn example() -> Self {
        Self {
            time: 1_797_392_401,
            gacha_type: 302,
            items: vec![11_301],
            radiance: None,
        }
    }

    /// `wish` in the route's terms, or `None` when any part of it is not
    /// known for certain: no banner, no time, or an item `data` lacks.
    ///
    /// `client_version` is the running client's ("OSRELWin7.3.0_R…").
    pub fn read(
        wish: &GachaWish,
        data: &AnimeGameData,
        client_version: Option<&str>,
    ) -> Option<Self> {
        let cards = data.character_cards().ok()?;
        let items = wish
            .items
            .iter()
            .map(|id| {
                if let Some(avatar) = cards.get(id) {
                    return Some(*avatar);
                }
                let known = data.get_weapon(*id).is_ok() || data.get_character(*id).is_ok();
                known.then_some(*id)
            })
            .collect::<Option<Vec<u32>>>()?;
        let gacha_type = wish.gacha_type?;
        let radiance = RADIANCE_BANNERS
            .contains(&gacha_type)
            .then(|| radiance_field(dotted_version(client_version?)?))
            .flatten()
            .map(|field| wish.flags.contains(&field));
        Some(Self {
            time: wish.sent_ms? / 1000,
            gacha_type,
            items,
            radiance,
        })
    }
}

#[derive(Serialize)]
struct Body<'a> {
    uid: String,
    wishes: &'a [LiveWish],
}

/// What the tracker's answer means for the wishes that were sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// Stored (or known, or unreadable to it): done with them.
    Taken,
    /// Sending the same again changes nothing.
    Refused,
    /// The tracker holds as many as it takes: nothing more this login.
    Full,
    /// Not now: keep them and try again later.
    Later,
}

impl Answer {
    /// By the contract's answer table; a status of 0 or below is the app's
    /// own (not reached, signed out).
    fn read(status: i32, body: &str) -> Self {
        let code = error_code(body).0;
        match (status, code.as_str()) {
            (200..=299, _) => Self::Taken,
            (409, "live_wishes_full") => Self::Full,
            // No account yet: the login's snapshot makes it.
            (409, "wish_conflict") | (404, "no_account") => Self::Later,
            (401 | 408 | 429, _) => Self::Later,
            (400..=499, _) => Self::Refused,
            _ => Self::Later,
        }
    }
}

/// The wishes of this login that the tracker has not had.
#[derive(Clone, Default)]
pub struct LiveWishes {
    state: Arc<Mutex<State>>,
    changed: Arc<Notify>,
}

#[derive(Default)]
struct State {
    /// Counts logins, so that an answer never touches the next one's wishes.
    login: u64,
    uid: Option<u32>,
    /// Oldest first, each with its number.
    waiting: VecDeque<(u64, LiveWish)>,
    next_number: u64,
    not_before: Option<Instant>,
    failures: u32,
    full: bool,
}

/// One request's wishes.
struct Batch {
    login: u64,
    /// The newest wish's number in it.
    last: u64,
    wishes: usize,
    body: String,
}

enum Next {
    /// Nothing to send until something changes.
    Nothing,
    At(Instant),
    Send(Batch),
}

impl LiveWishes {
    /// A new login: the previous one's unsent wishes are dropped.
    pub(crate) fn new_login(&self) {
        let mut state = self.state.lock().unwrap();
        *state = State {
            login: state.login + 1,
            next_number: state.next_number,
            ..State::default()
        };
        drop(state);
        self.changed.notify_one();
    }

    /// The login's UID: until it is known its wishes wait.
    pub(crate) fn bind(&self, uid: u32) {
        let mut state = self.state.lock().unwrap();
        if state.uid.replace(uid) != Some(uid) {
            drop(state);
            self.changed.notify_one();
        }
    }

    pub(crate) fn push(&self, wish: LiveWish) {
        let mut state = self.state.lock().unwrap();
        if state.full {
            return;
        }
        let number = state.next_number;
        state.next_number += 1;
        state.waiting.push_back((number, wish));
        if state.waiting.len() > MAX_WAITING {
            state.waiting.pop_front();
        }
        drop(state);
        self.changed.notify_one();
    }

    fn next(&self, now: Instant) -> Next {
        let state = self.state.lock().unwrap();
        let (Some(uid), Some((last, _))) = (state.uid, state.waiting.back()) else {
            return Next::Nothing;
        };
        if let Some(at) = state.not_before.filter(|at| *at > now) {
            return Next::At(at);
        }
        let wishes: Vec<LiveWish> = state.waiting.iter().map(|(_, wish)| wish.clone()).collect();
        let body = Body {
            uid: uid.to_string(),
            wishes: &wishes,
        };
        Next::Send(Batch {
            login: state.login,
            last: *last,
            wishes: wishes.len(),
            body: serde_json::to_string(&body).expect("numbers and text always serialize"),
        })
    }

    /// The app does not allow a send now.
    fn hold(&self, now: Instant) {
        self.state.lock().unwrap().not_before = Some(now + RECHECK);
    }

    fn answered(&self, batch: &Batch, answer: Answer, now: Instant) {
        let mut state = self.state.lock().unwrap();
        if state.login != batch.login {
            return;
        }
        match answer {
            Answer::Taken | Answer::Refused => {
                state.waiting.retain(|(number, _)| *number > batch.last);
                state.failures = 0;
                state.not_before = Some(now + SEND_EVERY);
            }
            Answer::Full => {
                state.waiting.clear();
                state.full = true;
            }
            Answer::Later => {
                let wait = FIRST_RETRY * 2u32.pow(state.failures.min(6));
                state.failures += 1;
                state.not_before = Some(now + wait.min(MAX_RETRY));
            }
        }
    }
}

/// What an app brings to [`send`].
pub trait LiveSender {
    /// Whether wishes may go to the tracker now: signed in (or a verified
    /// key), sending wishes on, and a tracker that says it takes them
    /// ([`crate::live::accepts_live_wishes`]).
    fn allowed(&self) -> bool;

    /// `POST /wishes/live` with `body`: the status and the answer, or a
    /// status of 0 or below when there was none.
    fn post(&self, body: String) -> impl Future<Output = (i32, String)> + Send;

    fn sleep_until(&self, at: Instant) -> impl Future<Output = ()> + Send;
}

/// Send `wishes` as they come, for as long as it is polled.
pub async fn send<S: LiveSender>(wishes: LiveWishes, sender: S) {
    loop {
        let now = Instant::now();
        match wishes.next(now) {
            Next::Nothing => wishes.changed.notified().await,
            // A new login (and a wish in it) must not sit out the previous
            // one's wait.
            Next::At(at) => tokio::select! {
                () = sender.sleep_until(at) => {}
                () = wishes.changed.notified() => {}
            },
            Next::Send(_) if !sender.allowed() => wishes.hold(now),
            Next::Send(batch) => {
                let (status, body) = sender.post(batch.body.clone()).await;
                let answer = Answer::read(status, &body);
                let number = |key: &str| {
                    serde_json::from_str::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|body| body.get(key)?.as_u64())
                };
                tracing::info!(
                    wishes = batch.wishes,
                    status,
                    code = error_code(&body).0,
                    stored = number("stored"),
                    known = number("known"),
                    rejected = number("rejected"),
                    ?answer,
                    "sent live wishes"
                );
                wishes.answered(&batch, answer, Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UID: u32 = 812_345_678;

    fn wish(time: u64) -> LiveWish {
        LiveWish {
            time,
            gacha_type: 302,
            items: vec![11_301],
            radiance: None,
        }
    }

    fn batch(wishes: &LiveWishes, now: Instant) -> Option<Batch> {
        match wishes.next(now) {
            Next::Send(batch) => Some(batch),
            _ => None,
        }
    }

    fn times(batch: &Batch) -> Vec<u64> {
        let body: serde_json::Value = serde_json::from_str(&batch.body).unwrap();
        let wishes = body["wishes"].as_array().unwrap();
        wishes.iter().map(|w| w["time"].as_u64().unwrap()).collect()
    }

    fn logged_in() -> LiveWishes {
        let wishes = LiveWishes::default();
        wishes.bind(UID);
        wishes
    }

    /// The tracker's own fixture (`packages/shared/test/fixtures/`
    /// `live-wishes.json` there), from replies as the game sends them: the
    /// characters as cards.
    #[test]
    fn the_request_is_the_trackers_fixture() {
        let data = pinned_data();
        let text = include_str!("../../tests/fixtures/live-wishes.json");
        let fixture: serde_json::Value = serde_json::from_str(text).unwrap();
        let ten = GachaWish {
            gacha_type: Some(301),
            pulls: 10,
            items: vec![
                14302, 15401, 14302, 12305, 1089, 15301, 12305, 11301, 15302, 13303,
            ],
            flags: vec![7, 400],
            sent_ms: Some(1_797_392_365_987),
        };
        let one = GachaWish {
            gacha_type: Some(302),
            pulls: 1,
            items: vec![11_301],
            flags: vec![400],
            sent_ms: Some(1_797_392_401_000),
        };
        let wishes = logged_in();
        for wish in [&ten, &one] {
            wishes.push(LiveWish::read(wish, data, Some("OSRELWin7.3.0_R1_S2_D3")).unwrap());
        }
        let body = batch(&wishes, Instant::now()).unwrap().body;
        // Byte for byte but for the file's line breaks: the keys in its order.
        let text: String = text.split_whitespace().collect();
        assert!(
            text.starts_with(&format!(r#"{{"request":{body},"#)),
            "{body}"
        );
        for answer in ["new", "again"] {
            let answer = fixture["answers"][answer].to_string();
            assert_eq!(Answer::read(200, &answer), Answer::Taken);
        }
    }

    /// The game data releases are built with.
    fn pinned_data() -> &'static AnimeGameData {
        static DATA: std::sync::OnceLock<AnimeGameData> = std::sync::OnceLock::new();
        DATA.get_or_init(|| {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../game-data");
            let pinned = teyvatme_game_data::Pinned::open(path).unwrap();
            let mut data = AnimeGameData::new();
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(data.update_from(&pinned))
                .unwrap();
            data
        })
    }

    #[test]
    fn radiance_is_said_only_for_a_version_whose_flag_is_known() {
        let data = pinned_data();
        let mut wish = GachaWish {
            gacha_type: Some(400),
            pulls: 1,
            items: vec![1002],
            flags: vec![3, 462],
            sent_ms: Some(1_797_392_365_000),
        };
        let read = |wish: &GachaWish, version| LiveWish::read(wish, data, version).unwrap();
        assert_eq!(read(&wish, Some("OSRELWin7.2.0_R1")).radiance, Some(true));
        assert_eq!(read(&wish, Some("OSRELWin7.3.0_R1")).radiance, Some(false));
        assert_eq!(read(&wish, Some("OSRELWin7.4.0_R1")).radiance, None);
        assert_eq!(read(&wish, None).radiance, None);
        wish.gacha_type = Some(200);
        assert_eq!(read(&wish, Some("OSRELWin7.2.0_R1")).radiance, None);
    }

    #[test]
    fn a_wish_that_is_not_known_whole_is_left_to_the_official_history() {
        let data = pinned_data();
        let wish = GachaWish {
            gacha_type: Some(301),
            pulls: 1,
            items: vec![1002],
            flags: Vec::new(),
            sent_ms: Some(1_797_392_365_000),
        };
        assert_eq!(
            LiveWish::read(&wish, data, None).unwrap().items,
            [10_000_002]
        );
        let unknown_item = GachaWish {
            items: vec![4999],
            ..wish.clone()
        };
        assert_eq!(LiveWish::read(&unknown_item, data, None), None);
        let no_banner = GachaWish {
            gacha_type: None,
            ..wish.clone()
        };
        assert_eq!(LiveWish::read(&no_banner, data, None), None);
        let no_time = GachaWish {
            sent_ms: None,
            ..wish
        };
        assert_eq!(LiveWish::read(&no_time, data, None), None);
    }

    #[test]
    fn wishes_wait_for_the_logins_uid_and_go_with_the_login() {
        let now = Instant::now();
        let wishes = LiveWishes::default();
        wishes.push(wish(1));
        assert!(batch(&wishes, now).is_none(), "whose wish is not known");
        wishes.bind(UID);
        let sent = batch(&wishes, now).unwrap();
        assert!(sent.body.contains(r#""uid":"812345678""#), "{}", sent.body);

        wishes.new_login();
        wishes.push(wish(2));
        assert!(batch(&wishes, now).is_none());
        wishes.bind(UID + 1);
        // The previous login's answer arrives: not about these.
        wishes.answered(&sent, Answer::Taken, now);
        assert_eq!(times(&batch(&wishes, now).unwrap()), [2]);
    }

    #[test]
    fn a_wish_made_during_a_send_goes_with_the_next_one() {
        let now = Instant::now();
        let wishes = logged_in();
        wishes.push(wish(1));
        let sent = batch(&wishes, now).unwrap();
        wishes.push(wish(2));
        wishes.answered(&sent, Answer::Taken, now);
        assert!(batch(&wishes, now).is_none(), "too soon");
        assert_eq!(times(&batch(&wishes, now + SEND_EVERY).unwrap()), [2]);
    }

    #[test]
    fn a_failed_send_is_kept_and_tried_later_and_a_full_tracker_gets_no_more() {
        let now = Instant::now();
        let wishes = logged_in();
        wishes.push(wish(1));
        let sent = batch(&wishes, now).unwrap();
        wishes.answered(&sent, Answer::Later, now);
        assert!(batch(&wishes, now + SEND_EVERY).is_none());
        let later = now + FIRST_RETRY;
        let again = batch(&wishes, later).unwrap();
        assert_eq!(times(&again), [1]);
        wishes.answered(&again, Answer::Later, later);
        assert!(batch(&wishes, later + FIRST_RETRY).is_none(), "backs off");
        for _ in 0..40 {
            wishes.answered(&again, Answer::Later, later);
        }
        assert!(batch(&wishes, later + MAX_RETRY).is_some());

        wishes.answered(&again, Answer::Full, later);
        wishes.push(wish(2));
        assert!(batch(&wishes, later + MAX_RETRY).is_none());
        wishes.new_login();
        wishes.bind(UID);
        wishes.push(wish(3));
        assert!(batch(&wishes, later).is_some(), "a new login tries again");
    }

    #[test]
    fn at_most_two_hundred_wait_and_the_oldest_goes_first() {
        let wishes = logged_in();
        for time in 0..=MAX_WAITING as u64 {
            wishes.push(wish(time));
        }
        let sent = times(&batch(&wishes, Instant::now()).unwrap());
        assert_eq!(sent.len(), MAX_WAITING);
        assert_eq!((sent[0], sent[MAX_WAITING - 1]), (1, MAX_WAITING as u64));
    }

    #[test]
    fn the_answers_follow_the_contract() {
        let read = |status, code: &str| {
            Answer::read(
                status,
                &serde_json::json!({"error": {"code": code}}).to_string(),
            )
        };
        assert_eq!(read(404, "no_account"), Answer::Later);
        assert_eq!(read(409, "live_wishes_full"), Answer::Full);
        assert_eq!(read(409, "wish_conflict"), Answer::Later);
        assert_eq!(read(409, "uid_mismatch"), Answer::Refused);
        for status in [400, 403, 404, 413] {
            assert_eq!(read(status, "x"), Answer::Refused, "{status}");
        }
        for status in [-1, 0, 401, 429, 500, 503] {
            assert_eq!(read(status, "x"), Answer::Later, "{status}");
        }
    }

    /// Answers each request in turn, and never really waits.
    struct Fake {
        allowed: Mutex<VecDeque<bool>>,
        answers: Mutex<VecDeque<(i32, &'static str)>>,
        bodies: Arc<Mutex<Vec<String>>>,
    }

    impl LiveSender for Fake {
        fn allowed(&self) -> bool {
            self.allowed.lock().unwrap().pop_front().unwrap_or(true)
        }

        async fn post(&self, body: String) -> (i32, String) {
            self.bodies.lock().unwrap().push(body);
            let answer = self.answers.lock().unwrap().pop_front();
            let (status, body) = answer.unwrap_or((200, "{}"));
            (status, body.to_owned())
        }

        async fn sleep_until(&self, _at: Instant) {
            std::future::pending().await
        }
    }

    #[test]
    fn nothing_is_sent_while_the_app_does_not_allow_it() {
        let wishes = logged_in();
        wishes.push(wish(1));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let fake = Fake {
            allowed: Mutex::new(VecDeque::from([false])),
            answers: Mutex::default(),
            bodies: Arc::clone(&bodies),
        };
        let mut task = std::pin::pin!(send(wishes.clone(), fake));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(task.as_mut().poll(&mut cx).is_pending());
        assert!(bodies.lock().unwrap().is_empty());
        // The next login's first wish does not wait for the recheck.
        wishes.new_login();
        wishes.bind(UID);
        wishes.push(wish(2));
        assert!(task.as_mut().poll(&mut cx).is_pending());
        assert_eq!(bodies.lock().unwrap().len(), 1);
    }
}
