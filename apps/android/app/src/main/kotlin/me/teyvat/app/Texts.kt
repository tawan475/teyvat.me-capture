// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

package me.teyvat.app

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** The hero's title (also the notification's title). */
fun Hero.title(): Int = when (this) {
    Hero.CaptureOff -> R.string.home_capture_off_title
    Hero.Starting -> R.string.home_starting_title
    Hero.Waiting -> R.string.home_waiting_title
    // At the title screen: still waiting for the game's login (spec 4.1.1).
    Hero.GameDetected, Hero.GameAlreadyOpen -> R.string.home_waiting_title
    Hero.LoginSeen -> R.string.home_login_seen_title
    Hero.Decrypting -> R.string.home_decrypting_title
    Hero.Done -> R.string.home_done_title
    Hero.MissedAlreadyRunning, Hero.MissedCaptureStopped -> R.string.home_missed_title
    Hero.KeyLost -> R.string.home_key_lost_title
}

/**
 * Whether times show in 12 hours ("2:45 PM"), from the phone's own setting
 * (Settings > System > Date & time > Use 24-hour format). Read at start and
 * each time the app comes to the front.
 */
object Clock {
    @Volatile
    var twelveHour = false
        private set

    fun refresh(context: Context) {
        twelveHour = !android.text.format.DateFormat.is24HourFormat(context)
    }
}

/** A time of day: `HH:mm`, or `h:mm a` when the phone uses 12 hours. */
fun hhmm(at: Long): String =
    SimpleDateFormat(if (Clock.twelveHour) "h:mm a" else "HH:mm", Locale.ROOT).format(Date(at))

/** The hero's line under the title. */
fun Hero.line(context: Context, summary: Summary): String = when (this) {
    Hero.CaptureOff -> context.getString(R.string.home_capture_off_line)
    Hero.Starting -> context.getString(R.string.home_starting_line)
    Hero.Waiting -> context.getString(R.string.home_waiting_line)
    Hero.GameDetected -> context.getString(R.string.home_detected_line)
    Hero.GameAlreadyOpen -> context.getString(R.string.home_already_open_line)
    Hero.LoginSeen -> context.getString(R.string.home_login_seen_enter)
    Hero.Decrypting, Hero.Done -> context.getString(R.string.home_decrypting_line, summary.keyAt?.let(::hhmm) ?: "")
    Hero.MissedAlreadyRunning -> context.getString(R.string.home_missed_running_line)
    Hero.MissedCaptureStopped -> context.getString(R.string.home_missed_stopped_line)
    Hero.KeyLost -> context.getString(R.string.home_key_lost_line)
}

/** The newest activity event (the notification's text, History's red dot). */
fun activityLine(summary: Summary): ActivityEvent? = summary.events.lastOrNull()

fun ActivityEvent.line() = "${hhmm(at)} · $text"

/** The decoder's activity lines (written in English) in the app's language. */
fun nativeEventText(text: String): String {
    val context = runCatching { TeyvatApp.instance }.getOrNull() ?: return text
    val id = when (text) {
        "Game connected" -> R.string.event_game_connected
        "Login seen" -> R.string.home_login_seen_title
        "Login detected" -> R.string.event_key_found
        "Session key not found" -> R.string.event_key_lost
        "Account data captured" -> R.string.event_data_captured
        else -> null
    }
    if (id != null) return context.getString(id)
    val incomplete = "Export incomplete: "
    if (text.startsWith(incomplete)) return context.getString(R.string.event_export_incomplete, text.removePrefix(incomplete))
    return text
}

/** Thousands grouped: `1,684`. */
fun grouped(n: Int): String = String.format(Locale.US, "%,d", n)

/** The short form of the embedded game data (its dump commit). */
fun gameDataLabel(summary: Summary) = summary.gameData?.take(7) ?: "unknown"

object Links {
    const val SOURCE = "https://github.com/tawan475/teyvat.me-capture"
    const val ISSUES = "https://github.com/tawan475/teyvat.me-capture/issues/new"
    const val DISCORD = "https://discord.gg/W6GUY3UtAx"
    const val KOFI = "https://ko-fi.com/tawan475"
    const val DEFAULT_TRACKER_API = "https://teyvat.me/api"
    const val STARDB_ACHIEVEMENTS = "https://stardb.gg/import"
    const val SEELIE_ACHIEVEMENTS = "https://seelie.me/achievements"
    const val PAIMON_WISH_IMPORT = "https://paimon.moe/wish/import"
    const val STARDB_WISH_IMPORT = "https://stardb.gg/en/genshin/wish-import"

    /** The tracker's API address (Settings › Tracker › Advanced; [Tracker.setApi]). */
    val trackerApi: String
        get() = runCatching {
            TeyvatApp.instance.getSharedPreferences("tracker", Context.MODE_PRIVATE).getString("api", null)
        }.getOrNull() ?: DEFAULT_TRACKER_API

    /** The tracker's site: the API address without `/api`. */
    val trackerSite: String get() = trackerApi.removeSuffix("/api")
    val trackerHost: String get() = Uri.parse(trackerApi).host ?: trackerApi

    /** The first of the game's apps that is installed, with how to open it. */
    private fun installedGame(context: Context): Pair<String, Intent>? =
        GameVpnService.GAME_PACKAGES.firstNotNullOfOrNull { game ->
            context.packageManager.getLaunchIntentForPackage(game)?.let { game to it }
        }

    fun gameLaunch(context: Context): Intent? = installedGame(context)?.second

    /** Android has no API to stop another app: its App info page has Force stop. */
    fun gameAppInfo(context: Context): Intent {
        val game = installedGame(context)?.first ?: GameVpnService.GAME_PACKAGES.first()
        return Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$game"))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
}
