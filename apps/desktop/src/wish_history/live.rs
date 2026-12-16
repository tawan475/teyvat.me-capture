// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! Sending each wish as it is made ([`teyvatme_core::wish::live`]) with the
//! credential the history sync uses, under the same switch.

use std::time::{Duration, Instant};

use teyvatme_core::wish::live::LiveSender;
use tokio::sync::watch;

use super::credential_for;
use super::tracker::{Tracker, TrackerCredential};
use crate::app::SavedAppState;
use crate::signin::TrackerAuth;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct Sender {
    saved_state_rx: watch::Receiver<SavedAppState>,
    auth: TrackerAuth,
    http: reqwest::Client,
}

impl Sender {
    pub(super) fn new(saved_state_rx: watch::Receiver<SavedAppState>, auth: TrackerAuth) -> Self {
        let http = crate::http_client_builder()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .expect("the TLS backend must initialise for any HTTP request to work");
        Self {
            saved_state_rx,
            auth,
            http,
        }
    }

    /// Where wishes go now, or `None` when they may not.
    fn target(&self) -> Option<(String, TrackerCredential)> {
        let state = crate::app::background_state(
            &self.saved_state_rx.borrow(),
            &self.auth.status().borrow(),
        );
        credential_for(&state, &self.auth).filter(|(base, _)| crate::monitor::live_wishes(base))
    }
}

impl LiveSender for Sender {
    fn allowed(&self) -> bool {
        self.target().is_some()
    }

    async fn post(&self, body: String) -> (i32, String) {
        let Some((base_url, credential)) = self.target() else {
            return (0, String::new());
        };
        let tracker = Tracker {
            http: self.http.clone(),
            base_url,
            credential,
        };
        tracker.live(body).await
    }

    async fn sleep_until(&self, at: Instant) {
        tokio::time::sleep_until(at.into()).await;
    }
}
