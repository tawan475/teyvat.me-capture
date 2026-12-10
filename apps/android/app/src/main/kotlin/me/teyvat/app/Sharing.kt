// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

package me.teyvat.app

import androidx.annotation.StringRes

/** The Sharing screen's presets. */
enum class SharePreset { Everything, Builds, Custom }

/**
 * One part of the export a tracker upload can leave out (Settings ›
 * Sharing). [key] is its name in the upload's `gi_off` list: a contract
 * with the tracker, the same as the desktop's (`teyvatme_core::sharing`),
 * and the order here is that list's.
 */
enum class SharePart(val key: String, @StringRes val title: Int, @StringRes val line: Int) {
    Characters("characters", R.string.share_part_characters, R.string.share_part_characters_line),
    Weapons("weapons", R.string.share_part_weapons, R.string.share_part_weapons_line),
    Artifacts("artifacts", R.string.share_part_artifacts, R.string.share_part_artifacts_line),
    Materials("materials", R.string.share_part_materials, R.string.share_part_materials_line),
    Profile("gi_player.profile", R.string.share_part_profile, R.string.share_part_profile_line),
    Numbers("gi_player.numbers", R.string.share_part_numbers, R.string.share_part_numbers_line),
    Achievements("gi_achievements", R.string.share_part_achievements, R.string.share_part_achievements_line),
    Anecdotes("gi_anecdotes", R.string.share_part_anecdotes, R.string.share_part_anecdotes_line),
    Tasks("gi_tasks", R.string.share_part_tasks, R.string.share_part_tasks_line),
    Endgame("gi_endgame", R.string.share_part_endgame, R.string.share_part_endgame_line),
    Exploration("gi_exploration", R.string.share_part_exploration, R.string.share_part_exploration_line),
    Collections("gi_collections", R.string.share_part_collections, R.string.share_part_collections_line),
    Wardrobe("gi_wardrobe", R.string.share_part_wardrobe, R.string.share_part_wardrobe_line),
    Teapot("gi_teapot", R.string.share_part_teapot, R.string.share_part_teapot_line),
    Events("gi_events", R.string.share_part_events, R.string.share_part_events_line),
    Miliastra("gi_miliastra", R.string.share_part_miliastra, R.string.share_part_miliastra_line),
    /** `gi_chests`: tracker uploads only. As [CHESTS_DEFAULT_ON] until the user picks; no preset changes it. */
    Chests("gi_chests", R.string.share_part_chests, R.string.share_part_chests_line),

    /** `gi_objects`: tracker uploads only. On until switched off; no preset changes it. */
    Objects("gi_objects", R.string.share_part_objects, R.string.share_part_objects_line),
    ;

    companion object {
        /** The screen's groups, in order: their name and parts. */
        val GROUPS: List<Pair<Int, List<SharePart>>> = listOf(
            R.string.share_group_builds to listOf(Characters, Weapons, Artifacts, Materials),
            R.string.share_group_account to listOf(Profile, Numbers),
            R.string.share_group_progress to listOf(Achievements, Anecdotes, Tasks, Endgame, Exploration, Collections),
            R.string.share_group_home to listOf(Wardrobe, Teapot, Events, Miliastra, Chests, Objects),
        )

        /**
         * Whether the chests ([Chests]) are shared on an install that never touched the switch, new or
         * existing (the user's call, 2026-11-30: on; they go only to tracker uploads). Equal to the
         * desktop's `teyvatme_core::sharing::CHESTS_DEFAULT_ON`.
         */
        const val CHESTS_DEFAULT_ON = true

        /**
         * The saved set's word for "the user switched the chests on", kept while [CHESTS_DEFAULT_ON] is false
         * (a name in the set says a part is off). Handed to the native side with the names; never in `gi_off`.
         */
        const val CHESTS_ON = "+gi_chests"

        /**
         * The saved set's word for "the user switched the chests off", kept while [CHESTS_DEFAULT_ON] is
         * true. A bare `gi_chests` in a saved set is ignored: this branch's builds from before the default
         * was decided saved it for everyone who had not switched the chests on, touched or not. Never in
         * `gi_off`; the native side is told `gi_chests`.
         */
        const val CHESTS_OFF = "-gi_chests"

        /** "Builds only": the four build sections and the account numbers, nothing else (the chests and world objects as they are). */
        val BUILDS_ONLY_OFF: Set<String> =
            entries.filter { it !in GROUPS[0].second && it != Numbers && it != Chests && it != Objects }.map { it.key }.toSet()

        /** Whether [part] is off in a saved set (for the chests, only the user's word counts). */
        fun isOff(part: SharePart, off: Set<String>): Boolean = when (part) {
            Chests -> CHESTS_OFF in off || (!CHESTS_DEFAULT_ON && CHESTS_ON !in off)
            else -> part.key in off
        }

        /** The parts that are off, in the contract's order (unknown names dropped). */
        fun off(off: Set<String>): List<SharePart> = entries.filter { isOff(it, off) }

        /**
         * The saved set for these parts off: their names, and for the chests the word for the user's choice
         * when it is not the default ([CHESTS_OFF] or [CHESTS_ON]).
         */
        fun saved(offKeys: Set<String>): Set<String> {
            val keys = entries.filter { it != Chests && it.key in offKeys }.map { it.key }.toSet()
            val chestsOff = Chests.key in offKeys
            return keys + listOfNotNull(
                CHESTS_OFF.takeIf { CHESTS_DEFAULT_ON && chestsOff },
                CHESTS_ON.takeIf { !CHESTS_DEFAULT_ON && !chestsOff },
            )
        }

        /** The saved set with one switch flipped. */
        fun switched(off: Set<String>, part: SharePart, on: Boolean): Set<String> {
            val keys = off(off).map { it.key }.toSet()
            return saved(if (on) keys - part.key else keys + part.key)
        }

        /** A preset's set ([target]) with the chests and world objects switches as [current] has them: no preset changes them. */
        fun keepingChests(target: Set<String>, current: Set<String>): Set<String> {
            val keys = off(target).map { it.key }.toSet() - Chests.key - Objects.key
            return saved(keys + listOf(Chests, Objects).filter { isOff(it, current) }.map { it.key })
        }

        /** [off] for [NativeBridge.setSharing], with [CHESTS_ON] when the chests are shared. */
        fun names(off: Set<String>): String =
            (off(off).map { it.key } + listOfNotNull(CHESTS_ON.takeIf { !CHESTS_DEFAULT_ON && !isOff(Chests, off) }))
                .joinToString(",")

        /** The preset a set of switches is: a fixed one when it equals theirs (unless Custom was picked). The chests are no preset's. */
        fun preset(off: Set<String>, customPicked: Boolean): SharePreset {
            val set = off(off).map { it.key }.toSet() - Chests.key - Objects.key
            return when {
                customPicked -> SharePreset.Custom
                set.isEmpty() -> SharePreset.Everything
                set == BUILDS_ONLY_OFF -> SharePreset.Builds
                else -> SharePreset.Custom
            }
        }

        /**
         * Whether uploads are placed by the capture's UID: signed in with
         * scope `uid` (or a scope not known yet), or with a key that is not
         * one account's (`gdt_import_…`). No way to upload counts as by UID:
         * sending the UID is what uploads always did.
         */
        fun routesByUid(scope: String?, signedIn: Boolean, key: String?): Boolean = when {
            signedIn -> scope != "account"
            else -> key?.startsWith("gdt_import_") != true
        }
    }
}
