<!-- SPDX-License-Identifier: MIT -->
<!-- Copyright (c) 2026 tawan475 -->

# Leyline

The Teyvat record format: GOOD, plus everything else your account holds.

For people writing a reader: [teyvat.me/developers](https://teyvat.me/developers).

Teyvat.me Capture writes your account as Leyline JSON. Leyline is
GOOD-compatible: a [GOOD](https://frzyc.github.io/genshin-optimizer/#/doc)
file, the format Genshin Optimizer reads, with optional `gi_*` keys of
Teyvat.me's own beside GOOD's. Genshin Optimizer and any GOOD reader load it
and skip the extra keys. The file still says `"format": "GOOD"`.

Every field, with its type and meaning: [`leyline.d.ts`](leyline.d.ts) (also
served at https://teyvat.me/developers/leyline.d.ts).

## What it sends, and where

On the developer page: [what a file holds](https://teyvat.me/developers#file) and
[uploads](https://teyvat.me/developers#upload).

| | Save / Copy (a Leyline file) | Upload to a tracker |
|---|---|---|
| GOOD: `characters`, `weapons`, `artifacts`, `materials`, `timestamp` | yes, filtered by your export settings | yes, the whole account |
| [`leyline`](https://teyvat.me/developers#file) (the Leyline version, `1`) | yes | yes |
| `gi_achievements`, `gi_achievement_times`, `gi_player`, `gi_characters`, `gi_anecdotes`, `gi_tasks`, `gi_collections`, `gi_wardrobe`, `gi_exploration`, `gi_achievement_progress`, `gi_achievement_counts`, `gi_events`, `gi_teapot`, `gi_miliastra`, `gi_endgame` | yes | yes |
| [`gi_guid` and `gi_exp`](https://teyvat.me/developers#gi_guid) on each weapon and artifact | no | yes |
| `gi_rolls` on each artifact (every substat roll, in order) | yes | yes |
| `gi_capture` (why the snapshot was taken) | no | yes |
| `gi_off` (the parts you chose not to share, see below) | no | yes |
| `gi_chests` (the chests seen and opened, with where they are and what they gave; on unless switched off) | no | yes |

A tracker also gets three more payloads, typed in the same file:

- **Live sync**: the [Leyline delta](https://teyvat.me/developers#live) (`LeylineDelta`), the
  changes since the newest snapshot, sent in small steps while you play.
  Each also carries the account's totals after it (`sum`).
- **Wish history** (`WishImport`): new wish records, after you open
  Wish → History in game.
- **Live wishes** (`LiveWishes`): each wish seconds after it was made, until
  the wish history has it.

## Keys of its own

Each key links to its entry on the [developer page](https://teyvat.me/developers#keys).

| Key | What it holds |
|---|---|
| [`leyline`](https://teyvat.me/developers#file) | The Leyline version: `1`. On every export; a file from before it has none. |
| [`gi_achievements`](https://teyvat.me/developers#gi_achievements) | Achievement ids done. |
| [`gi_achievement_times`](https://teyvat.me/developers#gi_achievement_times) | When each was done, for those the game timed. |
| [`gi_player`](https://teyvat.me/developers#gi_player) | Adventure Rank and EXP, World Level, resin at login, Story Keys, stamina, the UID, and the nickname, signature, name card, profile picture and birthday. |
| [`gi_characters`](https://teyvat.me/developers#gi_characters) | Per character: friendship, friendship EXP, when they joined, and EXP into the level. |
| [`gi_anecdotes`](https://teyvat.me/developers#gi_anecdotes) | The Travel Accounts book: every anecdote met and its state, areas, reward track, last wish. |
| [`gi_tasks`](https://teyvat.me/developers#gi_tasks) | What a planner can tick: commissions, the Spiral Abyss, expeditions, realm currency, Welkin Moon, the Epitomized Path, the resin clock, the resin spent today, and weekly boss discounts, boss respawns, Adventure Rank rewards claimed, and login event calendars. |
| [`gi_collections`](https://teyvat.me/developers#gi_collections) | What you've collected: the Radiant Spincrystals in your Serenitea Pot, the Archive, enemies defeated, the Adventurer Handbook, Aranara, your TCG cards and decks, your recipes, and Hangout Events, monsters seen, furnishing blueprints, and crafting, forging and processing recipes, TCG challenges, the music game, furnishing sets, companions' rewards and NPCs met, and the quests finished or in progress. |
| [`gi_achievement_progress`](https://teyvat.me/developers#gi_achievement_progress) | How far each unfinished achievement is. |
| `gi_achievement_counts` | The count the game holds for each finished achievement it sent one for: it keeps running past the goal. From 1.18.9. |
| [`gi_events`](https://teyvat.me/developers#gi_events) | The events running and your progress in each. |
| [`gi_teapot`](https://teyvat.me/developers#gi_teapot) | The Serenitea Pot's comfort per realm. |
| [`gi_miliastra`](https://teyvat.me/developers#gi_miliastra) | Miliastra Wonderland cosmetics owned. |
| [`gi_exploration`](https://teyvat.me/developers#gi_exploration) | Statues of The Seven, offerings, the map points and areas you've unlocked, exploration per area, reputation, domains cleared and Natlan's tribal chapters. |
| [`gi_wardrobe`](https://teyvat.me/developers#gi_wardrobe) | Outfits, wind gliders, weapon skins and sprint trails you own and who wears them, and your saved teams. From 1.18.6 also the namecards you own, once you opened the namecard picker in that login; from 1.18.7 live sync sends that list too. |
| [`gi_endgame`](https://teyvat.me/developers#gi_endgame) | The Imaginarium Theater season you're in, the difficulty you picked and the acts you cleared; your Stygian Onslaught records (difficulty, time per boss, your team). |
| `gi_rolls` | On each artifact: every substat roll in the game's order, two digits a roll: the line (index into `substats`) and the tier (1 = that stat's lowest roll at this rarity). Absent when a roll is unknown to the game data or belongs to another rarity, when the artifact has none, and on the five stars the "fake 4th line" option rewrote (any +0 to +3 one still holding an unactivated substat). In saved files and uploads, and live sync sends its changes. |
| [`gi_capture`](https://teyvat.me/developers#gi_capture) | Uploads only: why this snapshot was taken, and which game login it belongs to. |
| `gi_chests` | From 1.18.8. Uploads only, and only with Settings › Sharing › Chests switched on (on by default): the real tiered chests this login's packets showed in your own world, `seen` (still closed when the upload was made: scene, group, config, tier, x, y, z, state) and `opened` (opened while Capture ran: the same, with the time of the opening instead of the state), each a list of tuples a reader takes the first 8 numbers of. After those: the chest's gadget id, and on an opened chest what its opening gave (`[id, count, …]`: the items it dropped on the ground and the Mora, Primogems and other credits the game announced for it; absent when unknown). Nothing is recorded in another player's world; a new login starts both lists empty. Absent when nothing was seen, never `{}`. Never in a file Capture saves or copies. It rides on the snapshots that are sent anyway; with live sync off (snapshot mode), chests seen after the login's last other change are not sent. From 1.18.10, with live sync on, a chest you open is also sent to the tracker at once (a tracker that supports it), so the map shows it without waiting for the next snapshot. |
| `gi_objects` | From 1.18.11. Uploads only, and only with Settings › Sharing › Puzzles and Seelie switched on (on by default): the puzzle and exploration objects this login's packets showed in your own world (Seelie courts, elemental monuments, torch puzzles, hourglasses, challenge starters, rock and sand piles), `seen` as a list of tuples a reader takes the first 10 numbers of: scene, group, config, gadget id, x, y, z, the state the game last sent, when Capture saw it in that state, and the kind of object (1 Seelie court, 2 elemental monument, 3 torch puzzle, 4 desert hourglass, 5 time trial starter, 6 rock pile, 7 sand pile). Capture sends the state as it is and does not judge whether it means done. Nothing is recorded in another player's world; a new login starts the list empty. Absent when nothing was seen, never `{}`. Never in a file Capture saves or copies. With live sync on, a tracker that supports it also gets new and changed objects between snapshots. |
| `gi_off` | Uploads only: the parts switched off in Settings › Sharing, by name, `[]` when everything is shared (absent from builds before 1.18). A file exported from teyvat.me carries the list too when the capture had parts off; it leaves an empty list out, so there an absent key can also mean everything was shared. The names: `characters`, `weapons`, `artifacts`, `materials`, `gi_player.profile`, `gi_player.numbers`, `gi_achievements` (with its times and progress), `gi_anecdotes`, `gi_tasks`, `gi_endgame`, `gi_exploration`, `gi_collections`, `gi_wardrobe`, `gi_teapot`, `gi_events`, `gi_miliastra`, (from 1.18.8) `gi_chests`, and (from 1.18.11) `gi_objects`. `characters` covers `gi_characters` too. A part that is off is left out of the upload: its key is absent (for the four GOOD sections too, never an empty list), and live sync sends nothing under it. With `gi_player.numbers` off, `gi_player` still carries `uid` when uploads are placed by UID, `gi_tasks` has no `resin` or `resinSpent`, and `materials` has no `OriginalResin`; with `gi_teapot` off, `gi_tasks` has no `realm` and `materials` has no `RealmCurrency`. |

## Rules it keeps

Also on the [developer page](https://teyvat.me/developers#rules).

- **Only ever added to.** A key or field is never renamed or removed, so a
  reader written today keeps working. New ones are optional.
- **Left out, never guessed.** A value that wasn't captured, or doesn't pass
  its checks, is not there: never `null`, never a default made up.
- **Times are unix seconds,** except GOOD's own `timestamp` and the Leyline
  delta's `at` (milliseconds).
- **Ids are the game's own;** characters and weapons use GOOD keys. Names in a
  language come from the game data, not the file.
- **Personal text stays yours.** The file holds your UID; nothing in it is sent
  anywhere unless you pick a destination.

A few older fields predate these rules and keep their shape, since installed
apps and stored data rely on them. They are listed at the end of the types
file (§4).
