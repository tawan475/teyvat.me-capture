// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! The phone's decoder: the game packets the forwarder tees off go through
//! the same decode layer the desktop monitor and `--replay-export` run
//! (`teyvatme_core::decode`), into one [`PlayerData`] the app exports.
//!
//! It runs on its own thread for the life of the process, not of one VPN
//! session, so what was captured stays exportable after capture stops. The
//! app reads it through [`Decoder::summary`] (once a second, for the home
//! screen and the notification) and [`Decoder::export`].

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use flate2::read::GzDecoder;
use serde::Serialize;
use teyvatme_core::decode::{
    self, AppliedData, DataReplacement, DataVerdict, KeyReport, SnifferEvent, SnifferStats,
};
use teyvatme_core::good::{GiAbyss, GiCommissions, GiRealm, GiResin, GiTasks, GiWeeklyBosses};
use teyvatme_core::live::{
    Action, AttachAnswer, AttachRequest, BatchAnswer, ChestsAnswer, ChestsRequest, ImportAnswer,
    LiveSync, Reason,
};
use teyvatme_core::player_data::{
    ChestNews, ExportSettings, LOGIN_COMPLETE_QUIET_MS, LoginParts, PlayerData,
};
use teyvatme_core::recording;
use teyvatme_core::wish::hub::{WishHub, take_wish_events};
use teyvatme_game_data::AnimeGameData;
use teyvatme_protocol::{GamePacket, GameSniffer, KeyState};

use crate::wish::{WishSummary, Wishes};

/// `LINKTYPE_RAW`, what the tee carries: bare IP packets.
const LINKTYPE_RAW: u16 = 101;
/// Game packets still arriving this long after the last one the sniffer
/// could place mean it cannot follow the connection: its login was missed.
const STUCK_AFTER_MS: u64 = 5_000;
/// No game connection packets (UDP 22101–22102) for this long: the game is
/// closed, and the app waits for it again. In the world the connection is
/// never this quiet; a short trip to the background keeps the state.
const CONNECTION_QUIET_MS: u64 = 120_000;
/// The activity list keeps this many events.
const EVENTS: usize = 50;
/// The tiles' counts are rebuilt at most this often while data pours in.
const COUNTS_EVERY_MS: u64 = 1_000;

/// One line of the activity list.
#[derive(Clone, Debug, Serialize)]
pub struct Event {
    /// Unix milliseconds.
    pub at: u64,
    /// `ok`, `error` or `info`.
    pub kind: &'static str,
    pub text: String,
    /// A page about it (the release page of an update that was refused).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// What the home screen shows about the game, decided from its connection
/// (Android cannot see other apps' processes). Only the game's own
/// connection (UDP 22101–22102) counts: something under the game's UID
/// keeps opening TCP connections after the game is closed, so its HTTP
/// traffic says nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// No game connection.
    Waiting,
    /// The game connected (it does at the title screen), no login yet.
    GameDetected,
    /// The login's token exchange began (the first message under the
    /// dispatch key, `GetPlayerTokenReq`); the session key is not known yet.
    LoginSeen,
    /// The session key is known: the account's data decrypts.
    Decrypting,
    /// Decrypting, and the login's data has all arrived and gone quiet
    /// ([`State::settled`]): "Capture done".
    Done,
    /// Game traffic of a connection whose login was not seen.
    LaunchMissed,
    /// The session key search for this login gave up.
    KeyLost,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Counts {
    pub characters: usize,
    pub weapons: usize,
    pub artifacts: usize,
    pub materials: usize,
    pub achievements: usize,
    /// Travel Accounts recorded (`gi_anecdotes`: finished once, or state 3).
    pub anecdotes: usize,
}

/// When each class of data last changed (Unix ms), as the desktop's
/// `DataUpdated` stamps them: what an export needs and the auto-export's
/// signature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Updated {
    pub items: Option<u64>,
    pub characters: Option<u64>,
    pub achievements: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Player {
    pub ar: Option<u32>,
    pub wl: Option<u32>,
    /// `Asia`, `America`, `Europe`, `TW, HK, MO` or `China`.
    pub server: Option<&'static str>,
    /// For the tracker card's UID check (never logged).
    pub uid: Option<u32>,
}

/// Today on the home screen: the parts of `gi_tasks` it shows, each `None`
/// when the capture does not have it (never a guess).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Today {
    pub resin: Option<GiResin>,
    pub realm: Option<GiRealm>,
    pub commissions: Option<GiCommissions>,
    /// When each expedition out is done (unix s); empty: nobody is out.
    pub expeditions: Option<Vec<u32>>,
    pub weekly_bosses: Option<GiWeeklyBosses>,
    pub abyss: Option<GiAbyss>,
}

impl Today {
    fn of(tasks: &GiTasks) -> Option<Self> {
        let today = Self {
            resin: tasks.resin,
            realm: tasks.realm,
            commissions: tasks.commissions,
            expeditions: tasks
                .expeditions
                .as_ref()
                .map(|list| list.iter().map(|e| e.done_at).collect()),
            weekly_bosses: tasks.weekly_bosses,
            abyss: tasks.abyss,
        };
        let any = today.resin.is_some()
            || today.realm.is_some()
            || today.commissions.is_some()
            || today.expeditions.is_some()
            || today.weekly_bosses.is_some()
            || today.abyss.is_some();
        any.then_some(today)
    }
}

/// What [`Decoder::summary`] answers, as JSON for Kotlin.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// `None` until the game data is loaded (or when it failed: `error`).
    pub ready: bool,
    pub error: Option<String>,
    pub phase: Phase,
    /// The capture that is running lost the game's login before it.
    pub missed_by_restart: bool,
    /// The game's connection began before this capture (its handshake was
    /// not seen): "Game detected" for a game that was already open.
    pub already_open: bool,
    /// When this login's session key was found.
    pub key_at: Option<u64>,
    /// Bumped whenever the captured data changes.
    pub data_version: u64,
    pub updated: Updated,
    /// The newest data, of any class (properties included).
    pub data_at: Option<u64>,
    /// Which login the data is from, so the auto-export writes one file per
    /// login.
    pub login: u64,
    pub counts: Counts,
    pub player: Option<Player>,
    /// Today on the home screen, from the export's `gi_tasks`.
    pub today: Option<Today>,
    /// When this login's tasks were first read.
    pub tasks_at: Option<u64>,
    pub game_data: Option<&'static str>,
    pub events: Vec<Event>,
    /// The wish card ([`Wishes::summary`]), filled in by the decoder.
    pub wish: Option<WishSummary>,
    /// Every part of the login is held (`LoginParts::complete`): the app's
    /// automated upload and auto-export wait `LOGIN_COMPLETE_QUIET_MS`
    /// after the last data instead of their 5 s.
    pub login_complete: bool,
}

/// What a frame from the tee is.
enum Input {
    Packet(SystemTime, Vec<u8>),
    /// A VPN session began: traffic from here on is that capture's.
    CaptureStarted,
    /// Answered once everything sent before it is decoded.
    #[cfg(test)]
    Flush(mpsc::Sender<()>),
}

/// The connection the newest packets belong to.
#[derive(Debug, Default)]
struct Connection {
    /// Its login was seen (the sniffer concluded a new connection began).
    began_here: bool,
    key: Option<KeyState>,
    key_at: Option<u64>,
    recovery_failed: bool,
}

/// "Capture done" ([`State::settled`]), the desktop's snapshot timing: once
/// every part of the login is held (`LoginParts::complete`) quiet for
/// `LOGIN_COMPLETE_QUIET_MS` after the last data; else quiet this long,
/// the exploration points (sent 4-8 s after the bag) awaited up to
/// `SETTLE_EXPLORE_MS`, done after `SETTLE_MAX_MS` whatever comes.
const SETTLE_QUIET_MS: u64 = 5_000;
const SETTLE_EXPLORE_MS: u64 = 12_000;
const SETTLE_MAX_MS: u64 = 25_000;

struct State {
    /// What tracker uploads leave out (`NativeBridge.setSharing`), given to
    /// the player data once the game data has loaded.
    sharing: teyvatme_core::sharing::Sharing,
    player_data: Option<PlayerData>,
    error: Option<String>,
    replacement: DataReplacement,
    connection: Option<Connection>,
    /// The capture began while data or a connection was already held.
    restarted_mid_session: bool,
    /// The newest game packet, and the newest one the sniffer placed.
    last_game_packet: Option<u64>,
    last_placed: Option<u64>,
    /// When the running capture's first game packet came.
    capture_first_game_packet: Option<u64>,
    capture_started: Option<u64>,
    updated: Updated,
    data_at: Option<u64>,
    /// When this login's bag and characters were both in, and whether its
    /// data has settled since (kept until a new login: later changes don't
    /// undo it). A `Cell` because the phase is read through `&self`.
    settle_from: Option<u64>,
    settled: std::cell::Cell<bool>,
    data_version: u64,
    login: u64,
    counts: Counts,
    counts_version: u64,
    counts_at: u64,
    /// The newest export's `gi_tasks`, and when (and for which login) they
    /// were first read.
    tasks: Option<Today>,
    tasks_at: Option<u64>,
    tasks_login: Option<u64>,
    events: VecDeque<Event>,
    /// Live sync's sender (`teyvatme_core::live`); the app sends what it
    /// decides through the tracker sign-in.
    live: LiveSync,
}

impl State {
    fn new() -> Self {
        Self {
            sharing: Default::default(),
            player_data: None,
            error: None,
            replacement: DataReplacement::default(),
            connection: None,
            restarted_mid_session: false,
            last_game_packet: None,
            last_placed: None,
            capture_first_game_packet: None,
            capture_started: None,
            updated: Updated::default(),
            data_at: None,
            settle_from: None,
            settled: std::cell::Cell::new(false),
            data_version: 0,
            login: 0,
            counts: Counts::default(),
            counts_version: 0,
            counts_at: 0,
            tasks: None,
            tasks_at: None,
            tasks_login: None,
            events: VecDeque::new(),
            live: LiveSync::new(),
        }
    }

    fn event(&mut self, kind: &'static str, text: impl Into<String>) {
        self.event_with_link(kind, text, None);
    }

    fn event_with_link(
        &mut self,
        kind: &'static str,
        text: impl Into<String>,
        link: Option<String>,
    ) {
        let text = text.into();
        log::info!("activity: {text}");
        if self.events.len() == EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(Event {
            at: now_ms(),
            kind,
            text,
            link,
        });
    }

    /// The captured account's UID, once its data says.
    fn uid(&self) -> Option<u32> {
        self.player_data
            .as_ref()
            .and_then(|data| data.gi_player())
            .and_then(|player| player.uid)
    }

    fn phase(&self, now: u64) -> Phase {
        let connected = self
            .last_game_packet
            .is_some_and(|at| now.saturating_sub(at) < CONNECTION_QUIET_MS);
        if !connected {
            return Phase::Waiting;
        }
        let stuck = self.stuck(now);
        if let Some(connection) = &self.connection {
            if connection.key == Some(KeyState::Session) && !stuck {
                return if self.settled(now) {
                    Phase::Done
                } else {
                    Phase::Decrypting
                };
            }
            if connection.recovery_failed {
                return Phase::KeyLost;
            }
            if connection.began_here && connection.key == Some(KeyState::Dispatch) && !stuck {
                return Phase::LoginSeen;
            }
        }
        if stuck {
            Phase::LaunchMissed
        } else {
            Phase::GameDetected
        }
    }

    /// Game packets keep coming in this capture but the sniffer places none
    /// of them: the connection's login happened outside the capture.
    fn stuck(&self, now: u64) -> bool {
        let (Some(first), Some(last)) = (self.capture_first_game_packet, self.last_game_packet)
        else {
            return false;
        };
        if now.saturating_sub(last) > STUCK_AFTER_MS {
            return false;
        }
        let placed = self.last_placed.filter(|placed| *placed >= first);
        match placed {
            Some(placed) => last.saturating_sub(placed) > STUCK_AFTER_MS,
            None => last.saturating_sub(first) > STUCK_AFTER_MS,
        }
    }

    /// Which of the login's parts are held (`LoginParts`).
    fn login_parts(&self) -> LoginParts {
        self.player_data
            .as_ref()
            .map(PlayerData::login_parts)
            .unwrap_or_default()
    }

    /// Whether this login's data has settled, as the desktop decides it:
    /// quiet for [`LOGIN_COMPLETE_QUIET_MS`] once every part of the login
    /// is held; else quiet for [`SETTLE_QUIET_MS`] once the bag and
    /// characters are in, waiting for the exploration points up to
    /// [`SETTLE_EXPLORE_MS`], at most [`SETTLE_MAX_MS`]. Once true, true
    /// until a new login.
    fn settled(&self, now: u64) -> bool {
        if self.settled.get() {
            return true;
        }
        let (Some(from), Some(last)) = (self.settle_from, self.data_at) else {
            return false;
        };
        let login = self.login_parts();
        let since = now.saturating_sub(from);
        let done = if login.complete() {
            now.saturating_sub(last) >= LOGIN_COMPLETE_QUIET_MS || since >= SETTLE_MAX_MS
        } else {
            let quiet = now.saturating_sub(last) >= SETTLE_QUIET_MS;
            (quiet && (login.exploration || since >= SETTLE_EXPLORE_MS)) || since >= SETTLE_MAX_MS
        };
        if done {
            self.settled.set(true);
        }
        done
    }

    fn summary(&self) -> Summary {
        let now = now_ms();
        let player = self.player_data.as_ref().and_then(|data| data.gi_player());
        Summary {
            ready: self.player_data.is_some(),
            error: self.error.clone(),
            phase: self.phase(now),
            missed_by_restart: self.restarted_mid_session,
            already_open: !self.connection.as_ref().is_some_and(|c| c.began_here),
            key_at: self.connection.as_ref().and_then(|c| c.key_at),
            data_version: self.data_version,
            updated: self.updated,
            data_at: self.data_at,
            login: self.login,
            counts: self.counts,
            player: player.map(|player| Player {
                ar: player.ar,
                wl: player.wl,
                server: player.uid.and_then(server_of),
                uid: player.uid,
            }),
            today: self.tasks.clone(),
            tasks_at: self.tasks_at,
            game_data: embedded_game_data_sha(),
            events: self.events.iter().cloned().collect(),
            wish: None,
            login_complete: self.login_parts().complete(),
        }
    }

    /// Rebuild the tiles' counts when the data changed, at most once a
    /// second (`force` at the end of a burst).
    fn refresh_counts(&mut self, force: bool) {
        let now = now_ms();
        if self.counts_version == self.data_version
            || (!force && now.saturating_sub(self.counts_at) < COUNTS_EVERY_MS)
        {
            return;
        }
        let Some(data) = &self.player_data else {
            return;
        };
        let (good, report) = data.export_at(&ExportSettings::for_tracker(), now);
        let counts = report.counts();
        self.counts = Counts {
            characters: counts.characters,
            weapons: counts.weapons,
            artifacts: counts.artifacts,
            materials: counts.materials,
            achievements: counts.achievements,
            anecdotes: good.gi_anecdotes.as_ref().map_or(0, |book| {
                book.anecdotes
                    .values()
                    .filter(|a| a.finish_count > 0 || a.state == 3)
                    .count()
            }),
        };
        self.tasks = good.gi_tasks.as_ref().and_then(Today::of);
        if self.tasks.is_some() && self.tasks_login != Some(self.login) {
            self.tasks_login = Some(self.login);
            self.tasks_at = Some(now);
        }
        self.counts_version = self.data_version;
        self.counts_at = now;
    }
}

/// The server a UID is on, named for people (the region is read by
/// `region_for_uid`, shared with the desktop).
fn server_of(uid: u32) -> Option<&'static str> {
    match teyvatme_core::wish::hub::region_for_uid(uid)? {
        "os_usa" => Some("America"),
        "os_euro" => Some("Europe"),
        "os_asia" => Some("Asia"),
        "os_cht" => Some("TW, HK, MO"),
        _ => Some("China"),
    }
}

pub fn now_ms() -> u64 {
    unix_ms(SystemTime::now())
}

fn unix_ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// The decoder thread's handle.
pub struct Decoder {
    tx: Mutex<mpsc::Sender<Input>>,
    state: Arc<Mutex<State>>,
    /// The wish key the decoder hands on, and the history reader.
    pub wishes: Arc<Wishes>,
}

static DECODER: OnceLock<Decoder> = OnceLock::new();

/// The process's decoder, started on first use.
pub fn get() -> &'static Decoder {
    DECODER.get_or_init(Decoder::spawn)
}

impl Decoder {
    fn spawn() -> Self {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(State::new()));
        let thread_state = state.clone();
        let wishes = Arc::new(Wishes::new());
        let thread_wishes = Arc::clone(&wishes);
        thread::Builder::new()
            .name("teyvatme-decode".into())
            .spawn(move || run(rx, thread_state, &thread_wishes))
            .expect("the decoder thread starts");
        Self {
            tx: Mutex::new(tx),
            state,
            wishes,
        }
    }

    /// A game packet the tee copied (bare IP).
    pub fn packet(&self, at: SystemTime, data: Vec<u8>) {
        let _ = self.tx.lock().unwrap().send(Input::Packet(at, data));
    }

    pub fn capture_started(&self) {
        let _ = self.tx.lock().unwrap().send(Input::CaptureStarted);
    }

    /// An event from the app (an export, a capture start or stop).
    /// Which parts tracker uploads leave out. A change starts a new live
    /// journal once the switches were left alone
    /// (`LiveSync::note_sharing_changed`); the same set again does nothing.
    pub fn set_sharing(&self, sharing: teyvatme_core::sharing::Sharing) {
        let mut state = self.state.lock().unwrap();
        if state.sharing == sharing {
            return;
        }
        log::info!(
            "the parts shared with the tracker changed: off {:?}, by uid {}",
            sharing.off.names(),
            sharing.routes_by_uid
        );
        state.sharing = sharing.clone();
        if let Some(data) = &mut state.player_data {
            data.set_sharing(sharing);
        }
        state.live.note_sharing_changed(now_ms());
    }

    pub fn note(&self, kind: &'static str, text: &str, link: Option<String>) {
        self.state.lock().unwrap().event_with_link(kind, text, link);
    }

    pub fn summary_json(&self) -> String {
        let mut summary = self.state.lock().unwrap().summary();
        summary.wish = Some(self.wishes.summary());
        serde_json::to_string(&summary).unwrap_or_default()
    }

    /// The GOOD export with `settings` (the desktop's Genshin Optimizer
    /// settings, as JSON; empty for the defaults). `None` when nothing is
    /// captured yet.
    pub fn export(&self, settings: &str) -> Result<Option<String>> {
        let settings: ExportSettings = if settings.trim().is_empty() {
            ExportSettings::default()
        } else {
            serde_json::from_str(settings)?
        };
        let mut state = self.state.lock().unwrap();
        // A login caught halfway counts as nothing captured yet.
        let Some(data) = state
            .player_data
            .as_ref()
            .filter(|data| state.data_at.is_some() && data.missing_for(&settings).is_none())
        else {
            return Ok(None);
        };
        let (good, report) = data.export_at(&settings, now_ms());
        if !report.is_empty() {
            note_gaps(&mut state, &report.summary());
        }
        Ok(Some(serde_json::to_string(&good)?))
    }

    /// The tracker's snapshot (the whole account with item guids, the
    /// desktop's `live_export`), tagged with its `gi_capture`: the automated
    /// upload (`manual` false: in live mode only the game's full sends, else
    /// every change) or the Upload now button. `Ok(None)`: nothing captured;
    /// `Ok(Some(None))`: nothing to upload now (batches carry the changes).
    /// The ticket (0: none) goes back with [`Self::snapshot_answered`].
    pub fn tracker_export(
        &self,
        manual: bool,
        live_enabled: bool,
    ) -> Result<Option<Option<(u64, String)>>> {
        let mut state = state_ready(&self.state);
        let Some(state) = state.as_mut() else {
            return Ok(None);
        };
        let now = now_ms();
        let reason = if manual {
            Reason::Manual
        } else {
            match state.live.automation_reason(live_enabled, now) {
                Some(reason) => reason,
                None => return Ok(Some(None)),
            }
        };
        Ok(Some(Some(snapshot(state, reason, now)?)))
    }

    /// When live sync next has something to decide (Unix ms), if anything.
    pub fn live_next_tick(&self, live_enabled: bool) -> Option<u64> {
        let state = state_ready(&self.state)?;
        state.live.next_tick_ms(live_enabled, now_ms())
    }

    /// What live sync sends now: a snapshot it asked for (`S`, a ticket and
    /// the GOOD JSON), a batch (`B` and the GOOD-X delta JSON) or an attach
    /// (`A` and the request JSON, for `/irminsul/attach`) or a chest send
    /// (`C`, the stamp to report back, and the request JSON, for
    /// `/irminsul/chests`). `final_batch`, `chest_sends`, `object_sends`:
    /// the tracker's answers carry `upload.finalBatch`, `upload.liveChests`,
    /// `upload.liveObjects` (`Tracker.kt`).
    pub fn live_tick(
        &self,
        live_enabled: bool,
        final_batch: bool,
        chest_sends: bool,
        object_sends: bool,
    ) -> Result<Option<String>> {
        let mut state = state_ready(&self.state);
        let Some(state) = state.as_mut() else {
            return Ok(None);
        };
        let now = now_ms();
        let State {
            live, player_data, ..
        } = &mut **state;
        let Some(data) = player_data.as_ref() else {
            return Ok(None);
        };
        live.set_chest_sends(chest_sends);
        live.set_object_sends(object_sends);
        let action = live.tick(live_enabled, final_batch, now, || {
            let (good, _, keyed) = data.live_export(now);
            Some((good, keyed))
        });
        Ok(match action {
            Action::Nothing => None,
            Action::Snapshot(reason) => {
                log::info!("live sync: snapshot ({})", reason.as_str());
                let (ticket, json) = snapshot(state, reason, now)?;
                Some(format!("S{ticket}\n{json}"))
            }
            Action::Batch(delta) => {
                log::info!(
                    "live sync: sending batch {} ({} changes)",
                    delta.seq,
                    delta.changes.len()
                );
                Some(format!("B\n{}", serde_json::to_string(&delta)?))
            }
            Action::Attach { session } => {
                let uid = data.attach_uid();
                match (uid, data.gi_endgame()) {
                    (Some(uid), Some(gi_endgame)) => {
                        log::info!("live sync: sending the endgame parts (attach)");
                        let request = AttachRequest {
                            v: 1,
                            uid,
                            session,
                            gi_endgame,
                        };
                        match serde_json::to_string(&request) {
                            Ok(json) => Some(format!("A\n{json}")),
                            Err(error) => {
                                // `tick` set the attach's flight: answered
                                // here, or it would never end (and block a
                                // login's end on a final batch).
                                live.attach_answered(AttachAnswer::Dropped, now);
                                return Err(error.into());
                            }
                        }
                    }
                    _ => {
                        live.attach_answered(AttachAnswer::Dropped, now);
                        None
                    }
                }
            }
            Action::Chests { session, objects } => match data.chest_news(now / 1000, objects) {
                ChestNews::News(gi_chests, gi_objects, upto) => {
                    log::info!("live sync: sending chests");
                    let request = ChestsRequest {
                        v: 1,
                        uid: data.attach_uid(),
                        session,
                        gi_chests,
                        gi_objects,
                    };
                    match serde_json::to_string(&request) {
                        Ok(json) => Some(format!("C{upto}\n{json}")),
                        Err(error) => {
                            // `tick` set the send's flight: answered here,
                            // or no later one would ever go.
                            live.chests_answered(ChestsAnswer::Dropped, now);
                            return Err(error.into());
                        }
                    }
                }
                ChestNews::Held => {
                    live.chests_held(false, now);
                    None
                }
                ChestNews::Nothing => {
                    live.chests_held(true, now);
                    None
                }
            },
        })
    }

    /// The chest send finished: its HTTP status (0: no answer, -1: signed
    /// out), whether the error carried a code of the tracker's, and the
    /// stamp `live_tick` gave with it.
    pub fn chests_answered(&self, status: i32, coded: bool, upto: u64) {
        let answer = match u16::try_from(status) {
            Ok(status) => ChestsAnswer::of(status, coded),
            Err(_) => ChestsAnswer::Dropped,
        };
        log::info!("live sync: chests answer {answer:?}");
        let mut state = self.state.lock().unwrap();
        if answer == ChestsAnswer::Stored
            && let Some(data) = state.player_data.as_mut()
        {
            data.chests_sent(upto);
        }
        state.live.chests_answered(answer, now_ms());
    }

    /// The attach request finished: its HTTP status (0: no answer, -1:
    /// signed out).
    pub fn attach_answered(&self, status: i32) {
        let answer = match u16::try_from(status) {
            Ok(status) => AttachAnswer::of(status),
            Err(_) => AttachAnswer::Dropped,
        };
        log::info!("live sync: attach answer {answer:?}");
        self.state
            .lock()
            .unwrap()
            .live
            .attach_answered(answer, now_ms());
    }

    /// The snapshot upload `ticket` finished: the tracker's answer when it
    /// was stored.
    pub fn snapshot_answered(&self, ticket: u64, body: Option<&str>) {
        let answer = body.map(ImportAnswer::parse);
        if let Some(answer) = &answer {
            log::info!(
                "live sync: snapshot stored (live {}, watching {})",
                answer.base.is_some(),
                answer.watching
            );
        }
        self.state
            .lock()
            .unwrap()
            .live
            .snapshot_answered(ticket, answer, now_ms());
    }

    /// The batch request finished: its HTTP status (0: no answer, -1: signed
    /// out) and body.
    pub fn batch_answered(&self, status: i32, body: &str) {
        let answer = match u16::try_from(status) {
            Ok(status) => BatchAnswer::of(status, body),
            Err(_) => BatchAnswer::Refused,
        };
        log::info!("live sync: batch answer {answer:?}");
        self.state
            .lock()
            .unwrap()
            .live
            .batch_answered(answer, now_ms());
    }

    /// `{"gi_achievements": [...]}` as the desktop copies it for StarDB and
    /// Seelie.me; `None` before achievements were captured.
    pub fn achievements(&self) -> Option<String> {
        let state = self.state.lock().unwrap();
        state.updated.achievements?;
        let ids = state.player_data.as_ref()?.export_achievements().ok()?;
        Some(serde_json::json!({ "gi_achievements": ids }).to_string())
    }
}

pub(crate) fn load_game_data() -> Result<AnimeGameData> {
    static DATABASE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/game_data.gz"));
    AnimeGameData::new_from_reader(GzDecoder::new(DATABASE))
}

fn embedded_game_data_sha() -> Option<&'static str> {
    Some(env!("TEYVATME_GAME_DATA_SHA")).filter(|sha| !sha.is_empty())
}

/// The dispatch keys the desktop app embeds (apps/desktop/keys).
fn load_keys() -> Result<HashMap<u16, Vec<u8>>> {
    let keys: HashMap<u16, String> =
        serde_json::from_slice(include_bytes!("../../../desktop/keys/gi.json"))?;
    keys.iter()
        .map(|(id, key)| Ok((*id, BASE64_STANDARD.decode(key)?)))
        .collect()
}

/// An export left something out (a game patch the data does not know yet):
/// the activity list says so, as the desktop's toast does.
fn note_gaps(state: &mut State, summary: &str) {
    log::warn!("export dropped entities: {summary}");
    state.event("error", format!("Export incomplete: {summary}"));
}

/// The state, when the data is captured and is a whole account: a login
/// caught halfway (its bag without its characters) is never uploaded, or
/// the tracker would record an account with no characters.
fn state_ready(state: &Mutex<State>) -> Option<std::sync::MutexGuard<'_, State>> {
    let state = state.lock().unwrap();
    let whole = state
        .player_data
        .as_ref()
        .is_some_and(PlayerData::holds_account);
    (whole && state.data_at.is_some()).then_some(state)
}

/// The tracker export for a snapshot taken for `reason`, labelled with its
/// `gi_capture`, and the live sync ticket that follows its answer.
fn snapshot(state: &mut State, reason: Reason, now: u64) -> Result<(u64, String)> {
    let data = state.player_data.as_ref().expect("state_ready checked it");
    let (mut good, report, keyed) = data.live_export(now);
    if !report.is_empty() {
        note_gaps(state, &report.summary());
    }
    good.gi_capture = state.live.capture(reason);
    let json = good.upload_json()?;
    // A manual upload with no login yet carries no capture: nothing follows it.
    let ticket = if good.gi_capture.is_some() {
        state.live.snapshot_started(reason, keyed)
    } else {
        0
    };
    Ok((ticket, json))
}

/// The decoder thread: the game data is loaded first (packets queue
/// meanwhile), then every teed packet goes through the decode layer.
fn run(rx: mpsc::Receiver<Input>, state: Arc<Mutex<State>>, wishes: &Wishes) {
    let loaded = load_game_data().and_then(|data| Ok((data, load_keys()?)));
    let mut sniffer = match loaded {
        Ok((game_data, keys)) => {
            let mut state = state.lock().unwrap();
            let mut data = PlayerData::new(game_data).with_game_data_sha(embedded_game_data_sha());
            data.set_sharing(state.sharing.clone());
            state.player_data = Some(data);
            log::info!(
                "decoder ready, game data {}",
                embedded_game_data_sha().unwrap_or("unknown")
            );
            GameSniffer::new().set_initial_keys(keys)
        }
        Err(e) => {
            log::error!("decoder: cannot load the game data: {e:#}");
            state.lock().unwrap().error = Some(format!("{e:#}"));
            return;
        }
    };
    let mut generation = sniffer.session_generation();
    let mut stats = SnifferStats::default();
    let (events_tx, mut events_rx) = tokio::sync::mpsc::unbounded_channel();

    loop {
        let input = match rx.recv_timeout(Duration::from_millis(COUNTS_EVERY_MS)) {
            Ok(input) => input,
            Err(RecvTimeoutError::Timeout) => {
                state.lock().unwrap().refresh_counts(true);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match input {
            Input::CaptureStarted => {
                let mut state = state.lock().unwrap();
                let now = now_ms();
                state.restarted_mid_session = state.connection.is_some();
                state.capture_started = Some(now);
                state.capture_first_game_packet = None;
            }
            #[cfg(test)]
            Input::Flush(done) => {
                state.lock().unwrap().refresh_counts(true);
                let _ = done.send(());
            }
            Input::Packet(at, data) => {
                let at = unix_ms(at);
                {
                    let mut state = state.lock().unwrap();
                    state.last_game_packet = Some(at);
                    state.capture_first_game_packet.get_or_insert(at);
                }
                let Some(frame) = recording::as_ethernet(LINKTYPE_RAW, data) else {
                    continue;
                };
                stats.note_frame(
                    1,
                    decode::frame_direction(&frame, [crate::GAME_PORTS.0, crate::GAME_PORTS.1]),
                );
                decode::decode_one_packet(
                    &mut sniffer,
                    &mut generation,
                    frame,
                    &events_tx,
                    &mut stats,
                );
                while let Ok(event) = events_rx.try_recv() {
                    handle(&mut state.lock().unwrap(), event, at, wishes.hub());
                }
                state.lock().unwrap().refresh_counts(false);
            }
        }
    }
}

/// What the monitor does with one sniffer event, minus the UI, uploads and
/// the automation (the app runs those from the summary).
fn handle(state: &mut State, event: SnifferEvent, at: u64, hub: &WishHub) {
    match event {
        SnifferEvent::SessionReset => {
            if state.replacement.connection_reset() {
                // The login is over: a journal with anything in it ends on a
                // snapshot of the data as it is, before a new login replaces
                // it (the app's next live tick sends it).
                state.live.note_connection_ended();
            }
            state.connection = Some(Connection {
                began_here: true,
                ..Connection::default()
            });
            state.restarted_mid_session = false;
            state.last_placed = Some(at);
            state.event("info", "Game connected");
        }
        SnifferEvent::Packet(packet, report) => {
            state.last_placed = Some(at);
            note_key(state, report, at);
            let GamePacket::Commands(commands) = packet else {
                return;
            };
            if commands.is_empty() {
                return;
            }
            let mut classified = decode::classify_commands(&commands);
            // The chests' credit reason follows the running client's version.
            if let Some(data) = &mut state.player_data {
                decode::note_client_version(data, &classified);
            }
            // Wish history messages are not account data: they go to the
            // wish key's hub, not into the batch that may replace the data.
            let events = take_wish_events(&mut classified);
            if !events.is_empty() {
                let data = state.player_data.as_ref();
                hub.forward_live(events, state.uid(), |wish| data?.live_wish(wish));
            }
            apply(state, report, classified, at, hub);
        }
    }
}

fn note_key(state: &mut State, report: KeyReport, at: u64) {
    let connection = state.connection.get_or_insert_with(Connection::default);
    let mut found = false;
    let mut login = false;
    if connection.key != Some(report.state) {
        // The first message under the dispatch key is the token exchange:
        // the login itself, not just the game connecting.
        login = report.state == KeyState::Dispatch
            && connection.key.is_none_or(|key| key == KeyState::None);
        connection.key = Some(report.state);
        if report.state == KeyState::Session && connection.key_at.is_none() {
            connection.key_at = Some(at);
            found = true;
        }
    }
    let lost = report.recovery_failed && !connection.recovery_failed;
    connection.recovery_failed |= report.recovery_failed;
    if login {
        state.event("info", "Login seen");
    }
    if found {
        state.event("ok", "Login detected");
    }
    if lost {
        state.event("error", "Session key not found");
    }
}

fn apply(
    state: &mut State,
    report: KeyReport,
    mut classified: Vec<(u16, teyvatme_protocol::CommandMatch)>,
    at: u64,
    hub: &WishHub,
) {
    if classified.is_empty() {
        return;
    }
    let verdict = state
        .replacement
        .verdict_for_batch(report.state, &mut classified);
    match verdict {
        DataVerdict::Apply => {}
        DataVerdict::ReplaceThenApply => {
            // A new login: its key, if any, is not the old one's.
            hub.new_login();
            if let Some(data) = &mut state.player_data {
                data.reset();
            }
            state.live.note_data_replaced();
            state.updated = Updated::default();
            state.settle_from = None;
            state.settled.set(false);
            state.login += 1;
        }
        DataVerdict::Hold => return,
    }
    let Some(data) = &mut state.player_data else {
        return;
    };
    // After the replacement: the login's UID is the new data's.
    decode::adopt_login_uid(data, &verdict, report);
    let full_send = decode::full_send_in(&classified, data.item_count());
    let noted = decode::changes_in(&classified);
    data.set_clock(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    );
    let applied: AppliedData = decode::apply_commands(data, classified);
    // The chests start nothing, but a logout snapshot must not be skipped
    // while they hold news (no batch carries them).
    if applied.chests {
        state.live.note_chests_change();
    }
    // An opened chest goes at once where the tracker takes chest sends.
    if applied.chest_opened {
        state.live.note_chest_opened();
    }
    // World objects ride on chest sends where the tracker takes them.
    if applied.object_seen {
        state.live.note_object_seen();
    }
    if applied.object_changed {
        state.live.note_object_changed();
    }
    if !applied.any() {
        return;
    }
    if full_send {
        state.live.note_full_send();
    }
    state
        .live
        .note_change_at(noted + applied.live_updates, now_ms());
    if applied.endgame {
        state.live.note_endgame_change();
    }
    let first = state.data_at.is_none() || state.updated == Updated::default();
    if applied.items {
        state.updated.items = Some(at);
    }
    if applied.characters {
        state.updated.characters = Some(at);
    }
    if applied.achievements {
        state.updated.achievements = Some(at);
    }
    state.data_at = Some(at);
    if state.updated.items.is_some() && state.updated.characters.is_some() {
        state.settle_from.get_or_insert(at);
    }
    state.data_version += 1;
    // The login's UID binds its wish key; another UID is a new login.
    hub.note_uid(state.uid());
    if first && (applied.items || applied.characters) {
        state.event("ok", "Account data captured");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes a tee capture as the app would and writes its export with the
    /// tracker's settings (what `teyvatme --replay-export` writes), to
    /// compare the two. Personal data: run it on the phone by hand, with
    /// `TEYVATME_REPLAY_PCAP` and `TEYVATME_REPLAY_OUT` set.
    #[test]
    #[ignore]
    fn replays_a_tee_capture() {
        let pcap = std::env::var("TEYVATME_REPLAY_PCAP").expect("TEYVATME_REPLAY_PCAP");
        let out = std::env::var("TEYVATME_REPLAY_OUT").expect("TEYVATME_REPLAY_OUT");
        let decoder = Decoder::spawn();
        let mut recording = recording::Recording::open(std::path::Path::new(&pcap)).unwrap();
        let mut last = UNIX_EPOCH;
        while let Some(frame) = recording.next_frame().unwrap() {
            // The tee's own captures are bare IP; a desktop recording's
            // frames are Ethernet, whose header the tee never sees.
            let data = match frame.link_type {
                LINKTYPE_RAW => frame.data,
                1 if frame.data.len() > 14 => frame.data[14..].to_vec(),
                _ => continue,
            };
            let at = UNIX_EPOCH + Duration::from_nanos(frame.timestamp_ns.unwrap_or(0));
            last = at;
            decoder.packet(at, data);
        }
        let (done, flushed) = mpsc::channel();
        decoder.tx.lock().unwrap().send(Input::Flush(done)).unwrap();
        flushed.recv().unwrap();

        let state = decoder.state.lock().unwrap();
        let data = state.player_data.as_ref().expect("game data loaded");
        let (good, _) = data.export_at(&ExportSettings::for_tracker(), unix_ms(last));
        std::fs::write(&out, serde_json::to_string_pretty(&good).unwrap()).unwrap();
        println!(
            "phase {:?}, counts {:?}, events {:?}",
            state.phase(unix_ms(last)),
            state.counts,
            state.events.iter().map(|e| &e.text).collect::<Vec<_>>()
        );
        // Whether the wish key came through, never the URL itself.
        println!(
            "wish {:?}, url built: {}",
            decoder.wishes.summary(),
            decoder.wishes.url().is_some()
        );
    }

    #[test]
    fn servers_come_from_the_uid() {
        assert_eq!(server_of(812_345_678), Some("Asia"));
        assert_eq!(server_of(612_345_678), Some("America"));
        assert_eq!(server_of(1_812_345_678), Some("Asia"));
        assert_eq!(server_of(1_512_345_678), Some("China"));
        assert_eq!(server_of(12_345), None);
    }

    #[test]
    fn the_phase_follows_the_traffic() {
        let mut state = State::new();
        let now = 1_000_000;
        assert_eq!(state.phase(now), Phase::Waiting);

        // The game connected at its title screen: no login yet.
        state.capture_first_game_packet = Some(now - 2_000);
        state.last_game_packet = Some(now - 100);
        state.last_placed = Some(now - 100);
        state.connection = Some(Connection {
            began_here: true,
            ..Connection::default()
        });
        assert_eq!(state.phase(now), Phase::GameDetected);
        state.connection.as_mut().unwrap().key = Some(KeyState::None);
        assert_eq!(state.phase(now), Phase::GameDetected);

        // The token exchange: the login, before its key.
        state.connection.as_mut().unwrap().key = Some(KeyState::Dispatch);
        assert_eq!(state.phase(now), Phase::LoginSeen);

        state.connection.as_mut().unwrap().key = Some(KeyState::Session);
        assert_eq!(state.phase(now), Phase::Decrypting);

        // A minute in the background is still the same login.
        assert_eq!(state.phase(now + 60_000), Phase::Decrypting);

        // The bag and characters in, then quiet: done once the exploration
        // is in or 12 s pass; later data doesn't undo it.
        state.updated.items = Some(now);
        state.updated.characters = Some(now);
        state.settle_from = Some(now);
        state.data_at = Some(now + 4_000);
        assert_eq!(state.phase(now + 8_000), Phase::Decrypting);
        assert_eq!(state.phase(now + 12_500), Phase::Done);
        state.data_at = Some(now + 12_500);
        assert_eq!(state.phase(now + 12_500), Phase::Done);

        // The game closed: the data stays, the app waits for it again.
        let later = now + CONNECTION_QUIET_MS;
        assert_eq!(state.phase(later), Phase::Waiting);
    }

    #[test]
    fn login_seen_is_the_token_exchange_not_the_connection() {
        let mut state = State::new();
        state.connection = Some(Connection {
            began_here: true,
            ..Connection::default()
        });
        let report = |state: KeyState| KeyReport {
            state,
            recovery_failed: false,
            login_uid: None,
        };
        note_key(&mut state, report(KeyState::None), 1);
        assert!(state.events.is_empty(), "connecting is not logging in");
        note_key(&mut state, report(KeyState::Dispatch), 2);
        note_key(&mut state, report(KeyState::Dispatch), 3);
        note_key(&mut state, report(KeyState::Session), 4);
        let events: Vec<_> = state.events.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(events, ["Login seen", "Login detected"]);
    }

    #[test]
    fn game_traffic_the_sniffer_cannot_place_is_a_missed_launch() {
        let mut state = State::new();
        let now = 1_000_000;
        state.capture_first_game_packet = Some(now - 8_000);
        state.last_game_packet = Some(now - 100);
        assert_eq!(state.phase(now), Phase::LaunchMissed);

        // Not before a few seconds of it, though.
        state.capture_first_game_packet = Some(now - 1_000);
        assert_eq!(state.phase(now), Phase::GameDetected);
    }

    #[test]
    fn a_lost_key_is_reported() {
        let mut state = State::new();
        state.connection = Some(Connection {
            began_here: true,
            key: Some(KeyState::Dispatch),
            recovery_failed: true,
            ..Connection::default()
        });
        state.last_game_packet = Some(999_000);
        assert_eq!(state.phase(1_000_000), Phase::KeyLost);
        // Until the game is gone: then it waits for the next launch.
        assert_eq!(state.phase(999_000 + CONNECTION_QUIET_MS), Phase::Waiting);
    }

    #[test]
    fn the_activity_list_keeps_the_newest_fifty() {
        let mut state = State::new();
        for n in 0..60 {
            state.event("info", format!("event {n}"));
        }
        assert_eq!(state.events.len(), EVENTS);
        assert_eq!(state.events.front().unwrap().text, "event 10");
    }
}
