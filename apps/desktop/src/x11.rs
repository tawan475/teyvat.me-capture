// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! The window on Linux: opened through X11 (XWayland on a Wayland desktop)
//! when an X server answers.
//!
//! Wayland gives an app no way to hide its window, to bring a minimized one
//! back or even to learn that it was minimized, so there "minimize to tray"
//! went to the taskbar and the tray's Restore and Quit did nothing. X11 has
//! all three.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use egui_winit::winit::platform::x11::EventLoopBuilderExtX11 as _;
use egui_winit::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConnectionExt as _, EventMask, UNMAP_NOTIFY_EVENT, UnmapNotifyEvent,
};

/// The app's window, 0 until it is known to be on X11.
static WINDOW: AtomicU32 = AtomicU32::new(0);

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// `options` with the window on X11, if an X server answers.
pub fn prefer(options: eframe::NativeOptions) -> eframe::NativeOptions {
    // Asked first: winit makes one event loop per process, so there is no
    // second try if it can't reach the server.
    match x11rb::connect(None) {
        Ok(_) => eframe::NativeOptions {
            event_loop_builder: Some(Box::new(|builder| {
                builder.with_x11();
            })),
            ..options
        },
        Err(e) => {
            tracing::info!("no X server ({e}); the window is Wayland's and can't use the tray");
            options
        }
    }
}

/// Ask for a frame whenever the window manager changes the window's state.
/// The title bar's minimize sends the app no event a frame follows, so
/// without this a minimize meant for the tray stayed on the taskbar until
/// something else drew one. Blocks on its own connection; no polling.
pub fn watch_minimize(cc: &eframe::CreationContext<'_>) {
    let window = match cc.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Xlib(handle)) => handle.window as u32,
        Ok(RawWindowHandle::Xcb(handle)) => handle.window.get(),
        _ => return,
    };
    WINDOW.store(window, Ordering::Relaxed);
    let ctx = cc.egui_ctx.clone();
    let watch = move || -> Result<()> {
        let (conn, _) = x11rb::connect(None)?;
        let state = conn.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom;
        let events = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        conn.change_window_attributes(window, &events)?.check()?;
        loop {
            if let Event::PropertyNotify(event) = conn.wait_for_event()?
                && event.atom == state
            {
                ctx.request_repaint();
            }
        }
    };
    let spawned = std::thread::Builder::new()
        .name("minimize-watch".to_string())
        .spawn(move || {
            if let Err(e) = watch() {
                tracing::warn!("no longer told when the window is minimized: {e}");
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("could not watch for the window being minimized: {e}");
    }
}

/// Take the window off the taskbar, beside winit's own hide. That one only
/// unmaps the window, which a minimized window already is: the window manager
/// hears nothing and keeps it on the taskbar. What withdraws it in any state
/// is the notice ICCCM 4.1.4 asks for (Xlib's `XWithdrawWindow`).
pub fn withdraw() {
    let window = WINDOW.load(Ordering::Relaxed);
    if window == 0 {
        return;
    }
    let send = || -> Result<()> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let notice = UnmapNotifyEvent {
            response_type: UNMAP_NOTIFY_EVENT,
            sequence: 0,
            event: root,
            window,
            from_configure: false,
        };
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        conn.unmap_window(window)?;
        conn.send_event(false, root, mask, notice)?.check()?;
        Ok(())
    };
    if let Err(e) = send() {
        tracing::warn!("could not take the window off the taskbar: {e}");
    }
}

/// Whether an old-style (XEmbed) tray is there, which the icon falls back to
/// on X11 desktops without the newer kind.
fn old_tray() -> Result<bool> {
    let (conn, screen) = x11rb::connect(None)?;
    let name = format!("_NET_SYSTEM_TRAY_S{screen}");
    let tray = conn.intern_atom(false, name.as_bytes())?.reply()?.atom;
    Ok(conn.get_selection_owner(tray)?.reply()?.owner != x11rb::NONE)
}

/// Keep `ready` at whether a window hidden now could be brought back: it is
/// on X11, and a tray shows the icon. Plain GNOME has none, and one may come
/// up after the app at sign-in or go away. Called on the GTK thread, whose
/// loop then hears of every change.
pub fn follow_tray(ctx: &egui::Context, ready: std::sync::Arc<AtomicBool>) {
    use gtk::gio::prelude::*;
    use gtk::gio::{BusType, Cancellable, DBusProxy, DBusProxyFlags};

    /// Who tells icons and trays about each other (StatusNotifierItem).
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";

    if WINDOW.load(Ordering::Relaxed) == 0 {
        return;
    }
    let ctx = ctx.clone();
    let update = move |watcher: Option<&DBusProxy>| {
        let there = watcher.is_some_and(|watcher| watcher.g_name_owner().is_some())
            // The icon is GTK's, which is on Wayland where there is one.
            || (std::env::var_os("WAYLAND_DISPLAY").is_none() && old_tray().unwrap_or(false));
        if ready.swap(there, Ordering::Relaxed) != there {
            tracing::info!(there, "system tray");
            // A start in the tray waits for this (`run_frame`).
            ctx.request_repaint();
        }
    };
    let watcher = DBusProxy::for_bus_sync(
        BusType::Session,
        DBusProxyFlags::DO_NOT_LOAD_PROPERTIES | DBusProxyFlags::DO_NOT_AUTO_START,
        None,
        WATCHER,
        "/StatusNotifierWatcher",
        WATCHER,
        Cancellable::NONE,
    );
    match watcher {
        Ok(watcher) => {
            update(Some(&watcher));
            watcher.connect_g_name_owner_notify(move |watcher| update(Some(watcher)));
            // Followed for as long as the app runs.
            std::mem::forget(watcher);
        }
        Err(e) => {
            tracing::warn!("could not ask for the system tray: {e}");
            update(None);
        }
    }
}
