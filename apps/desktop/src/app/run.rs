// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! One frame: collect what the background answered, then draw the view.
//!
//! Cheap when idle: nothing here asks for a repaint by itself. The window
//! redraws when the background reports something (it calls
//! `request_repaint`), on input, and while something on screen animates
//! (a spinner, a flashing tile, a toast's timeout).

use std::sync::atomic::Ordering;
use std::time::Instant;

use egui::{Context, Frame};

use super::{
    Closing, HIDDEN_TO_TRAY, Onboarding, Page, StartWindow, TeyvatmeApp, UpdateMode, View,
};
use crate::activity::{Event, Kind, Topic};
use crate::game_watch::{GameStatus, MissedLaunch};
use crate::i18n::{tr, trf};
use crate::ui::toast::Action;
use crate::update::UpdateStatus;
use crate::{Message, State};

impl TeyvatmeApp {
    pub(super) fn run_frame(&mut self, ctx: &Context) {
        #[cfg(debug_assertions)]
        self.preview_tray(ctx);
        self.poll_background_results(ctx);
        #[cfg(windows)]
        self.release_settled_memory();

        // The title bar's own minimize button: on to the tray, when that is
        // where minimize goes. On Windows the button is caught before the
        // window minimizes (see `install_minimize_hook`).
        #[cfg(windows)]
        self.tray_minimize_hook(ctx);
        // The exe was launched again: that means "show me the app", whether
        // the window is minimized, in the tray or behind something.
        #[cfg(windows)]
        if super::WAKE_ASKED.swap(false, Ordering::Relaxed) {
            tracing::info!("a second launch asked for the window; bringing it to the front");
            super::restore_window(ctx);
        }
        let minimized = ctx.input(|i| i.viewport().minimized) == Some(true);
        // Windows: minimized some other way (Win+M). It stays on the taskbar,
        // since hiding a minimized window makes eframe spin a core.
        if cfg!(not(windows))
            && minimized
            && (!self.was_minimized || self.tray_when_ready)
            && self.saved_state.minimize_to_tray == Some(true)
            && !HIDDEN_TO_TRAY.load(Ordering::Relaxed)
            && self.tray_menu_ready.load(Ordering::Relaxed)
        {
            self.tray_when_ready = false;
            self.minimize(ctx, true);
        }
        self.was_minimized = minimized;
        let out_of_sight = HIDDEN_TO_TRAY.load(Ordering::Relaxed) || minimized;
        super::OUT_OF_SIGHT.store(out_of_sight, Ordering::Relaxed);
        if !out_of_sight {
            self.see_window(ctx);
        }

        match std::mem::replace(&mut self.start_window, StartWindow::AsIs) {
            StartWindow::AsIs => {}
            StartWindow::Minimized => {
                let to_tray = self.saved_state.minimize_to_tray == Some(true);
                tracing::info!(to_tray, "starting minimized");
                // Linux builds the tray on its own thread, after this frame:
                // on the taskbar until then.
                self.tray_when_ready = to_tray && !self.tray_menu_ready.load(Ordering::Relaxed);
                self.minimize(ctx, to_tray);
            }
            StartWindow::Front => {
                tracing::info!("relaunched after an update: bringing the window to the front");
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                self.toasts
                    .success(trf("Updated to {0}", &[&env!("CARGO_PKG_VERSION")]));
            }
        }

        // Background reports always reach the log; toasts only while seen.
        self.drain_activity(!out_of_sight);
        self.poll_update_status(ctx, out_of_sight);
        self.handle_close_request(ctx);
        self.update_tray_tooltip();

        // Nothing is drawn out of sight: eframe keeps running frames for a
        // minimized window, and anything animating would keep it at full rate.
        if out_of_sight {
            self.toasts.clear();
            let _ = self.saved_state_tx.send(self.saved_state.clone());
            // The tooltip's "12 min ago" moves on by itself: a frame a minute.
            if !self.tray_tooltip.is_empty() && self.state_rx.borrow().captured_at.is_some() {
                ctx.request_repaint_after(std::time::Duration::from_secs(60));
            }
            return;
        }

        if self.applied_theme != Some(self.saved_state.theme) {
            ctx.set_theme(self.saved_state.theme.preference());
            // The native title bar follows the same choice.
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(
                self.saved_state.theme.system_theme(),
            ));
            self.applied_theme = Some(self.saved_state.theme);
        }

        let app_state = self.state_rx.borrow_and_update().clone();
        #[cfg(debug_assertions)]
        let app_state = self.preview(app_state);
        #[cfg(debug_assertions)]
        self.preview_shot(ctx);
        self.poll_game_status(&app_state);
        // Warns once per occurrence that the captured account isn't the one
        // uploads go to.
        self.note_uid_mismatch(app_state.player.as_ref().and_then(|player| player.uid));
        // Ctrl+Shift+P opens Diagnostics, as it opened Power tools.
        let diagnostics = egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::P,
        );
        if ctx.input_mut(|i| i.consume_shortcut(&diagnostics)) {
            self.open_settings(Page::Diagnostics);
        }

        if matches!(app_state.state, State::Main)
            && !self.saved_state.onboarded
            && !matches!(self.view, View::FirstRun(_))
        {
            self.view = View::FirstRun(Onboarding::Welcome);
        }

        // The tracker's alert settings, as the monitor last heard them, are
        // kept with the settings (offline next time).
        if self.saved_state.tracker_alerts != app_state.tracker_alerts {
            self.saved_state.tracker_alerts = app_state.tracker_alerts;
        }
        // Capture switched to compatible mode by itself (or followed the
        // switch): kept for the next start.
        if app_state.compatible_capture != self.seen_compatible_capture {
            self.seen_compatible_capture = app_state.compatible_capture;
            if let Some(compatible) = app_state.compatible_capture {
                self.saved_state.compatible_capture = compatible;
            }
        }

        self.activity_anchor = None;

        // A new view (or settings page) fades in over a moment.
        if self.view != self.shown_view {
            self.shown_view = self.view;
            self.view_shown_at = std::time::Instant::now();
        }
        let fade = (self.view_shown_at.elapsed().as_secs_f32() / 0.16).min(1.0);
        if fade < 1.0 {
            ctx.request_repaint();
        }

        let pal = crate::ui::theme::palette(ctx);
        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal.bg))
            .show(ctx, |ui| {
                ui.multiply_opacity(0.35 + 0.65 * (1.0 - (1.0 - fade).powi(3)));
                // Over every screen but the first run's.
                if !matches!(self.view, View::FirstRun(_)) {
                    self.update_bar(ui);
                }
                self.draw_view(ui, &app_state);
            });

        self.activity_popover(ctx);
        self.launch_missed_dialog(ctx);
        self.address_dialog(ctx);

        if let Some(action) = self.toasts.show(ctx, 0.0) {
            self.handle_toast_action(ctx, action);
        }
        for (kind, text) in self.toasts.take_raised() {
            let topic = Topic::App;
            self.activity.push(match kind {
                Kind::Ok => Event::ok(topic, text),
                Kind::Info => Event::info(topic, text),
                Kind::Warn => Event::warn(topic, text),
                Kind::Error => Event::error(topic, text),
            });
        }

        let _ = self.saved_state_tx.send(self.saved_state.clone());
    }

    /// The view for this state: the main screen, Settings or the first run
    /// once started; the startup screens before (About and Diagnostics open
    /// from them too).
    fn draw_view(&mut self, ui: &mut egui::Ui, app_state: &crate::AppState) {
        match (&app_state.state, self.view) {
            (State::Main, View::Main) => self.home(ui, app_state),
            (State::Main, View::Settings(page)) => self.settings(ui, page),
            (State::Main, View::FirstRun(step)) => self.first_run(ui, step),
            (_, View::Settings(page)) if matches!(page, Page::About | Page::Diagnostics) => {
                self.settings(ui, page)
            }
            (state, _) => self.startup_screen(ui, state),
        }
    }

    /// Move the background's reports into the activity log, and toast the
    /// ones meant for the user. Out of sight only the newest success and the
    /// newest problem are kept for the return.
    fn drain_activity(&mut self, visible: bool) {
        while let Ok(event) = self.toast_rx.try_recv() {
            if event.toast {
                if event.kind == Kind::Error || event.kind == Kind::Warn {
                    self.held_problem = Some(event.clone());
                } else {
                    self.held_notice = Some(event.clone());
                }
            }
            self.activity.push(event);
        }
        if !visible {
            return;
        }
        for event in [self.held_notice.take(), self.held_problem.take()]
            .into_iter()
            .flatten()
        {
            let toast = self.toasts.quiet(event.kind, event.text);
            if let Some(path) = event.path {
                toast.action(Action::Show(path)).saved();
            } else if let Some(link) = event.link {
                toast.action(Action::ReleasePage(link));
            }
        }
    }

    /// The launch-missed dialog's once-per-cause rule, the game kill's
    /// answer, and when the session started decrypting.
    fn poll_game_status(&mut self, app_state: &crate::AppState) {
        match app_state.game_status {
            GameStatus::LaunchMissed(cause @ MissedLaunch::AlreadyRunning) => {
                if self.game_missed_modal_shown_for != Some(cause) {
                    self.game_missed_modal_shown_for = Some(cause);
                    self.game_missed_modal_open = true;
                }
            }
            GameStatus::LaunchMissed(MissedLaunch::CaptureStopped) => {}
            _ => self.game_missed_modal_shown_for = None,
        }
        if app_state.game_status == GameStatus::Decoding
            && self.last_game_status != GameStatus::Decoding
        {
            self.decoding_since = Some(chrono::Local::now());
            self.toasts
                .success(tr("Login detected · reading your data"));
        }
        if app_state.game_status == GameStatus::LaunchCaptured
            && self.last_game_status == GameStatus::NotRunning
        {
            self.toasts.info(tr("Genshin detected · enter the world"));
        }
        self.last_game_status = app_state.game_status;

        if let Some(rx) = &mut self.game_kill_rx {
            match rx.try_recv() {
                Ok(0) => {
                    self.game_kill_rx = None;
                    self.toasts.info(tr("No running Genshin to close"));
                }
                Ok(killed) => {
                    self.game_kill_rx = None;
                    self.toasts.success(if killed == 1 {
                        tr("Genshin closed. Start it again to capture.").to_owned()
                    } else {
                        closed_many(killed)
                    });
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    self.game_kill_rx = None;
                    self.toasts.error(tr("Can't reach the capture backend"));
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
            }
        }
    }

    /// Act on what the updater reports: say once per release (a Windows
    /// notification, which reaches a window in the tray) that a version is
    /// out or installed, mark the tray icon while one waits, and restart
    /// into an installed one by itself when that loses nothing
    /// ([`super::restart_due`]).
    fn poll_update_status(&mut self, ctx: &Context, out_of_sight: bool) {
        let status = self.update_status.borrow().clone();
        if status != self.seen_update_status {
            match &status {
                // Found, and left for the user: the setting is off (on, it
                // is installing already).
                // With Never check a release is only ever found by the
                // About page's button: the bar shows it, nothing else.
                UpdateStatus::Available(v)
                    if self.saved_state.update_mode() == UpdateMode::Tell =>
                {
                    self.update_notice(
                        &format!("out {v}"),
                        trf("Teyvat.me {0} is out", &[v]),
                        tr("Open Teyvat.me to update").to_owned(),
                    );
                }
                UpdateStatus::Ready(v) => {
                    self.update_ready_since = Some(Instant::now());
                    let text = if matches!(self.closing, Some(Closing::Installing { .. })) {
                        // Installed on the way out: nothing restarts.
                        tr("It runs the next time you start Teyvat.me")
                    } else if self.saved_state.auto_restart {
                        tr("It starts by itself once Genshin is closed, or restart Teyvat.me now")
                    } else {
                        tr("Restart Teyvat.me to use it")
                    };
                    self.update_notice(
                        &format!("ready {v}"),
                        trf("Teyvat.me {0} installed", &[v]),
                        text.to_owned(),
                    );
                }
                _ => {}
            }
            if !matches!(status, UpdateStatus::Ready(_)) {
                self.update_ready_since = None;
            }
            self.seen_update_status = status.clone();
            self.mark_tray(tray_marked(&status, self.saved_state.update_mode()));
        }
        let UpdateStatus::Ready(version) = &status else {
            return;
        };
        // A close under way is a close: never turned into a restart.
        if self.closing.is_some() {
            return;
        }
        let game = self.state_rx.borrow().game_status;
        let ready_for = self.update_ready_since.map(|at| at.elapsed());
        if super::restart_due(self.saved_state.auto_restart, ready_for, game, out_of_sight) {
            tracing::info!(
                "restarting into {version} by itself: Genshin is not running and the window is \
                 out of sight"
            );
            super::RESTART_QUIET.store(true, Ordering::SeqCst);
            self.restart_requested.store(true, Ordering::SeqCst);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.saved_state.auto_restart && out_of_sight && game == GameStatus::NotRunning {
            // Out of sight nothing else redraws: come back when the wait is up.
            ctx.request_repaint_after(
                super::AUTO_RESTART_AFTER.saturating_sub(ready_for.unwrap_or_default()),
            );
        }
    }

    /// Closing the window (its close button, the tray's Quit, "Close
    /// Teyvat.me" in the missed-launch modal) installs an update the check
    /// found first when updates install by themselves, then closes ([`super::install_on_close`]): the close is
    /// cancelled and asked again once the install ended or
    /// [`super::CLOSE_INSTALL_TIMEOUT`] is up. Capture stops and the
    /// executable is replaced in the same order as before (the install
    /// finishes before the window goes, so `Drop` finds nothing to wait
    /// for; a timed-out download is cancelled by it as today). Closing
    /// again while it waits closes at once. Nothing here relaunches: the
    /// restart flag stays off, so `main` returns.
    fn handle_close_request(&mut self, ctx: &Context) {
        let status = self.update_status.borrow().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            match &self.closing {
                Some(Closing::Now) => return,
                Some(Closing::Installing { version, .. }) => {
                    tracing::info!(
                        "closed again while {version} was installing; closing without waiting"
                    );
                    self.closing = Some(Closing::Now);
                    return;
                }
                None => {}
            }
            let restart = self.restart_requested.load(Ordering::SeqCst);
            let auto_install = self.saved_state.update_mode() == UpdateMode::Install;
            match super::install_on_close(&status, restart, auto_install) {
                super::OnClose::Close => {
                    self.closing = Some(Closing::Now);
                    return;
                }
                super::OnClose::Install => {
                    if let Err(e) = self.update_tx.send(crate::update::UpdateCommand::Install) {
                        tracing::warn!("could not ask for the install before closing: {e}");
                        self.closing = Some(Closing::Now);
                        return;
                    }
                }
                super::OnClose::WaitForInstall => {}
            }
            let version = status.pending().unwrap_or_default().to_owned();
            tracing::info!(
                "closing: installing {version} first (up to {:?})",
                super::CLOSE_INSTALL_TIMEOUT
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = Some(Closing::Installing {
                version,
                since: Instant::now(),
            });
            ctx.request_repaint();
            return;
        }
        let Some(Closing::Installing { version, since }) = &self.closing else {
            return;
        };
        let waited = since.elapsed();
        if super::close_wait_over(&status, waited) {
            match &status {
                UpdateStatus::Ready(_) => tracing::info!(
                    "{version} installed before closing; it runs from the next start"
                ),
                UpdateStatus::Available(_) | UpdateStatus::Installing(_) => {
                    tracing::warn!("{version} did not install within {waited:?}; closing anyway")
                }
                _ => tracing::warn!("{version} was not installed before closing ({status:?})"),
            }
            self.closing = Some(Closing::Now);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            // The status's changes repaint by themselves; the timeout needs
            // a frame of its own (out of sight nothing else draws).
            ctx.request_repaint_after(super::CLOSE_INSTALL_TIMEOUT.saturating_sub(waited));
        }
    }

    /// Keep the tray mark right when the setting changes under a release
    /// already found.
    pub(super) fn remark_tray(&mut self) {
        let status = self.update_status.borrow().clone();
        self.mark_tray(tray_marked(&status, self.saved_state.update_mode()));
    }

    /// A Windows notification about an update, once per `key` (a release
    /// and what is said about it) across runs.
    fn update_notice(&self, key: &str, title: String, text: String) {
        if !crate::update::note_once(crate::update::update_notice_marker().as_deref(), key) {
            return;
        }
        tracing::info!("update notice: {title} · {text}");
        std::thread::spawn(move || {
            if let Err(e) = crate::notify::show(&title, &text) {
                tracing::warn!("the update notice could not be shown: {e:#}");
            }
        });
    }

    /// Put the update mark on the tray icon, or take it off.
    fn mark_tray(&mut self, marked: bool) {
        if marked == self.tray_update_marked {
            return;
        }
        let Some(tray) = &self.tray_icon else {
            return;
        };
        if let Err(e) = tray.set_icon(super::load_tray_icon_marked(marked)) {
            tracing::debug!("could not set the tray icon: {e}");
            return;
        }
        self.tray_update_marked = marked;
    }

    /// "Teyvat.me · <the status strip's title>", and when the last capture
    /// was, on the tray icon; kept current while in the tray too (a frame a
    /// minute there, see `run_frame`). An update waiting comes first.
    fn update_tray_tooltip(&mut self) {
        let Some(tray) = &self.tray_icon else {
            return;
        };
        let (status, done, captured_at) = {
            let state = self.state_rx.borrow();
            (state.game_status, state.capture_done, state.captured_at)
        };
        let update = match &*self.update_status.borrow() {
            UpdateStatus::Ready(v) => Some(trf("{0} installed · restart to use it", &[v])),
            // Found under Never check: the bar alone says so.
            UpdateStatus::Available(_) if self.saved_state.update_mode() == UpdateMode::Never => {
                None
            }
            UpdateStatus::Available(v) | UpdateStatus::Installing(v) => {
                Some(trf("Update {0}", &[v]))
            }
            _ => None,
        };
        let text = tray_tooltip_text(
            super::home::strip_title(self.is_admin, status, done),
            captured_at.map(|at| (chrono::Local::now() - at).num_seconds().max(0)),
            update.as_deref(),
        );
        if text != self.tray_tooltip {
            if let Err(e) = tray.set_tooltip(Some(&text)) {
                tracing::debug!("could not set the tray tooltip: {e}");
            }
            self.tray_tooltip = text;
        }
    }

    pub(super) fn kill_game(&mut self) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if let Err(e) = self.ui_message_tx.send(Message::KillGame(tx)) {
            tracing::error!("Unable to send kill game message: {e}");
            self.toasts.error(tr("Can't reach the capture backend"));
        } else {
            self.game_kill_rx = Some(rx);
            self.toasts.info(tr("Closing Genshin…"));
        }
    }

    /// Relaunch elevated (`runas`), with the same arguments minus
    /// `--no-admin`, then close this copy.
    pub(super) fn restart_as_admin(&mut self, ctx: &Context) {
        #[cfg(windows)]
        {
            // `main` relaunches once the window is closed and the locks are
            // free; see `admin::ELEVATE_ON_RESTART`.
            crate::admin::ELEVATE_ON_RESTART.store(true, Ordering::SeqCst);
            self.restart_requested.store(true, Ordering::SeqCst);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }

    fn handle_toast_action(&mut self, ctx: &Context, action: Action) {
        match action {
            Action::Show(path) => crate::autostart::reveal_file(&path),
            Action::OpenAnyway(url) | Action::ReleasePage(url) => {
                ctx.open_url(egui::OpenUrl::new_tab(url))
            }
            Action::RetryUpload => {
                self.genshin_optimizer_request_export(super::OptimizerExportTarget::TrackerManual)
            }
        }
    }

    pub(super) fn open_settings(&mut self, page: Page) {
        // The Sharing page's "changed" note is for the visit it happened in.
        self.sharing_changed_at = None;
        if page == Page::Teyvatme || page == Page::Destinations {
            self.tracker_url_edit = self.saved_state.tracker_api_url.clone();
            if self.saved_state.tracker_sign_in != super::TrackerSignIn::SignedIn {
                self.request_tracker_verify();
            }
        }
        self.view = View::Settings(page);
    }

    pub(super) fn leave_settings(&mut self) {
        // Leaving the destination page re-verifies an edited key.
        if matches!(
            self.view,
            View::Settings(Page::Teyvatme | Page::Destinations)
        ) && self.saved_state.tracker_sign_in != super::TrackerSignIn::SignedIn
            && !self.saved_state.tracker_import_key.is_empty()
            && !self.saved_state.tracker_verified
        {
            self.request_tracker_verify();
        }
        self.view = View::Main;
    }

    /// The tracker's host, as the UI names it (`teyvat.me`).
    pub(super) fn tracker_host(&self) -> String {
        crate::signin::host_of(&self.saved_state.tracker_api_url)
            .unwrap_or_else(|| tr("the tracker").to_owned())
    }

    /// The tracker's website: the API address without its `/api`.
    pub(super) fn tracker_site(&self) -> String {
        let url = self.saved_state.tracker_api_url.trim_end_matches('/');
        url.strip_suffix("/api").unwrap_or(url).to_owned()
    }

    /// The signed-in user's dashboard, or the key's account's. A user-wide
    /// sign-in (uploads go by UID) opens the account the latest snapshot
    /// was stored under, once one has been, rather than the account list.
    pub(super) fn dashboard_url(&self) -> Option<String> {
        match &*self.auth_status_rx.borrow() {
            crate::signin::AuthStatus::SignedIn { whoami, .. } => {
                let fixed = whoami
                    .as_ref()
                    .filter(|w| w.scope == crate::signin::UploadScope::Account)
                    .and_then(|w| w.dashboard_url.clone());
                fixed
                    .or_else(|| {
                        crate::monitor::uploaded_account(&self.saved_state.tracker_api_url)
                            .map(|id| format!("{}/app/a/{id}", self.tracker_site()))
                    })
                    .or_else(|| whoami.as_ref().and_then(|w| w.dashboard_url.clone()))
            }
            _ => self
                .tracker_account
                .as_ref()
                .and_then(|account| account.dashboard_url.clone()),
        }
    }
}

/// The toast after closing more than one Genshin process.
#[rustfmt::skip]
fn closed_many(killed: impl std::fmt::Display) -> String {
    trf("Closed {0} Genshin processes. Start it again to capture.", &[&killed])
}

/// The tray icon's tooltip: an update waiting first, then the status strip's
/// title and, on a line of its own, how long ago the last capture was, when
/// there is one.
fn tray_tooltip_text(title: &str, since_capture: Option<i64>, update: Option<&str>) -> String {
    let mut text = match update {
        Some(update) => format!("Teyvat.me · {update}\n{title}"),
        None => format!("Teyvat.me · {title}"),
    };
    if let Some(seconds) = since_capture {
        text.push('\n');
        text.push_str(&trf(
            "Last capture {0}",
            &[&crate::ui::widgets::ago(seconds)],
        ));
    }
    text
}

/// Whether the tray icon carries the update mark: a version waits, or is
/// going in. Not for one only found under Never check (the bar alone shows
/// that, by the user's choice).
fn tray_marked(status: &UpdateStatus, mode: UpdateMode) -> bool {
    match status {
        UpdateStatus::Available(_) => mode != UpdateMode::Never,
        _ => status.pending().is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tray_tooltip_says_when_the_last_capture_was() {
        assert_eq!(
            tray_tooltip_text("Capture done", None, None),
            "Teyvat.me · Capture done"
        );
        assert_eq!(
            tray_tooltip_text("Capture done", Some(12 * 60 + 5), None),
            "Teyvat.me · Capture done\nLast capture 12 min ago"
        );
        // An update waiting is the first thing the tooltip says.
        assert_eq!(
            tray_tooltip_text(
                "Capture done",
                Some(12 * 60 + 5),
                Some("1.17.13 installed · restart to use it")
            ),
            "Teyvat.me · 1.17.13 installed · restart to use it\nCapture done\nLast capture 12 min ago"
        );
    }
}
