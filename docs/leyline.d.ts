// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

/**
 * Leyline, the Teyvat record format, as TypeScript. Served at
 * https://teyvat.me/developers/leyline.d.ts; the same bytes live in Capture's
 * docs/leyline.d.ts and the tracker's apps/tracker/public/developers/leyline.d.ts
 * — change both together. Prose: https://teyvat.me/developers and Capture's
 * docs/export-format.md.
 *
 * Leyline is GOOD, plus everything else your account holds: a GOOD file
 * (`format: 'GOOD'`) with optional `gi_*` keys beside GOOD's and its version in
 * `leyline`. Genshin Optimizer and any GOOD reader load it and skip the extra
 * keys. Types only.
 *
 *   1. Leyline          the export file / snapshot upload (GOOD + Teyvat.me's own keys)
 *   2. LeylineDelta     the Leyline delta: live sync's changes between snapshots
 *   3. WishImport       wish history sync
 *
 * Status tags on every part:
 *   [GOOD]      Genshin Optimizer's format. Not ours to change.
 *   [shipped]   In Teyvat.me Capture; "(x.y.z)" names the version that added a field.
 *   [unreleased] Built, not in a Capture release yet; the release names its version.
 *
 * The source of truth is Capture's `crates/core/src/good.rs`; a test there pins
 * the key names. Known quirks are listed at the end (§4).
 */

// ═════════════════════════════════════════════════════════════════════════════
// Conventions (what every Teyvat.me part follows; §4 lists where today's don't)
// ═════════════════════════════════════════════════════════════════════════════

/** Unix seconds. Every Teyvat.me time is this, except where noted. */
export type UnixSeconds = number
/** Unix milliseconds: only GOOD's own `timestamp` and the Leyline delta's `at`. */
export type UnixMs = number
/** A GOOD key: the English name stripped and PascalCased ("Hu Tao" → "HuTao"). */
export type GoodKey = string
/** A character's GOOD key; the Traveler carries the element ("TravelerCryo"). */
export type CharacterKey = GoodKey
/** The game's own numeric id (ExcelBinOutput row id); the tracker names it from the game data. */
export type GameId = number
/** A JSON object key holding a GameId (JSON keys are strings). */
export type IdKey = `${number}`
/** A u64 the game uses (item guids): a decimal string, since it doesn't fit a JS number. */
export type U64String = string

// Rules:
// - Every Teyvat.me key is optional and append-only: never renamed or removed, only added.
// - A value that wasn't captured, or failed its check, is left out: never `null`, never guessed.
// - Top-level keys are `gi_<snake_case>` (so they can't collide with GOOD's), besides `leyline`, the version;
//   fields inside are camelCase.
// - Something with a unique id is a Record keyed by that id; a list only when order or repeats matter.
// - Enumerations are lowercase strings, not the game's numbers.  (§4.3: anecdotes don't yet)
// - Readers treat an absent number as 0 (the game itself leaves zeros off the wire).

// ═════════════════════════════════════════════════════════════════════════════
// 1. The export file
// ═════════════════════════════════════════════════════════════════════════════

export interface Leyline {
  // ── GOOD ──────────────────────────────────────────────────────────── [GOOD]
  format: 'GOOD'
  version: 3
  /** What wrote the file: "Teyvat.me" from 1.3.0; earlier versions and irminsul wrote "Irminsul". */
  source: 'Teyvat.me' | 'Irminsul'
  /**
   * [shipped] (1.17.2) The Leyline version, Teyvat.me's own key (GOOD readers
   * skip it). Every export and snapshot upload has it; a file from before it has none.
   */
  leyline?: 1
  characters: GoodCharacter[]
  artifacts: (GoodArtifact & ArtifactRolls & ItemExtras)[]
  weapons: (GoodWeapon & ItemExtras)[]
  /** Material GOOD key → count. */
  materials: Record<GoodKey, number>
  /** When the data was captured. GOOD's field, so milliseconds. */
  timestamp?: UnixMs

  // ── Teyvat.me ─────────────────────────────────────────────────────────────
  /** [shipped] Achievement ids done. (§4.1: an older irminsul name, outside the gi_ pattern's spirit) */
  gi_achievements?: GameId[]
  /** [shipped] When each of `gi_achievements` was done; only those the game timed. */
  gi_achievement_times?: Record<IdKey, UnixSeconds>
  /** [shipped] Account values GOOD has no place for. */
  gi_player?: GiPlayer
  /** [shipped] Per character, keyed like `characters[].key`; only characters with a known value. */
  gi_characters?: Record<CharacterKey, GiCharacter>
  /** [shipped] The Travel Accounts book. */
  gi_anecdotes?: GiAnecdotes
  /** [shipped] What the Planner ticks its tasks from. */
  gi_tasks?: GiTasks
  /** [shipped] Why this snapshot was taken (live sync). Tracker uploads only. */
  gi_capture?: GiCapture
  /**
   * [1.18] The parts the user does not share (Settings › Sharing), `[]` when
   * everything is shared; absent from older builds. Capture writes it in
   * tracker uploads only, never in a file it saves. A part named here is
   * left out of the upload: for `characters`, `weapons`, `artifacts` and
   * `materials` the key itself is absent.
   * A file exported from teyvat.me carries it too, when the capture it came
   * from had parts off; there an absent key can also mean everything was
   * shared (an empty list is not written back).
   */
  gi_off?: GiOffPart[]
  /** [shipped] What the player has collected. */
  gi_collections?: GiCollections
  /** [shipped] What the characters own and wear, and the saved teams. */
  gi_wardrobe?: GiWardrobe
  /** [shipped] Exploration: Statues, offerings, map points, exploration, reputation. */
  gi_exploration?: GiExploration
  /** Endgame: the Imaginarium Theater's season state and the Stygian Onslaught's records. */
  gi_endgame?: GiEndgame
  /** [shipped] How far each unfinished achievement is, by achievement id (those with a total). */
  gi_achievement_progress?: Record<IdKey, { progress: number; total: number }>
  /**
   * The count the game holds for each finished achievement it sent one for, by achievement id
   * (80000-99999), ids ascending: it keeps running past the goal, so it is the goal or more
   * (1 to 4294967295). An id left out had no count; the key is left out when none had one,
   * never `{}`. At most 5,000 entries. In files and uploads, never in a live batch. From
   * Capture 1.18.9.
   */
  gi_achievement_counts?: Record<IdKey, number>
  /**
   * [shipped] The events running when the game was asked (right after login), by event id
   * (NewActivityExcelConfigData): this run's schedule id, when it opened and closes, and
   * its progress counters by watcher id (absent when it has none).
   */
  gi_events?: Record<
    IdKey,
    {
      schedule: GameId
      start: UnixSeconds
      end: UnixSeconds
      progress?: Record<IdKey, { progress: number; total: number; claimed: boolean }>
    }
  >
  /** [shipped] The Serenitea Pot. Its Trust Rank follows from `gi_tasks.realm.limit` (HomeWorldLevel). */
  gi_teapot?: {
    /** Comfort by realm (HomeWorldModule id): the mansion's and each outdoor block's. */
    comfort?: Record<IdKey, { mansion: number; blocks: number[] }>
  }
  /** [shipped] Miliastra Wonderland. */
  gi_miliastra?: {
    /** Cosmetics owned by id (outfits, effects...): when obtained, 0 when the game sent no time. */
    cosmetics?: Record<IdKey, UnixSeconds | 0>
  }
  /**
   * [1.18.8] The real tiered chests this login's packets showed in the player's own world:
   * those still closed, and those opened while Capture ran. Tracker uploads only (never in a file
   * Capture saves or copies); absent when the switch is off (then `gi_off` names it) or nothing was
   * seen this login, never `{}`. [1.18.10] A tracker that says `upload.liveChests` also gets each
   * opened chest at once in a chest send (section 1c); the snapshots still carry the whole lists.
   */
  gi_chests?: GiChests
  /**
   * [1.18.11] The puzzle and exploration objects this login's packets showed in the player's own
   * world, with the state each was last seen in. Tracker uploads only (never in a file Capture
   * saves or copies); absent when the switch is off (then `gi_off` names it) or nothing was seen
   * this login, never `{}`. A tracker that says `upload.liveObjects` also gets them in chest sends
   * (section 1c).
   */
  gi_objects?: GiObjects
}

// ── GOOD's own shapes ─────────────────────────────────────────────── [GOOD]

export interface GoodCharacter {
  key: CharacterKey
  level: number
  constellation: number
  ascension: number
  /** Base talent levels, without C3/C5. */
  talent: { auto: number; skill: number; burst: number }
}

export interface GoodWeapon {
  key: GoodKey
  level: number
  ascension: number
  refinement: number
  /** Who wears it: a character key; "Traveler" for any Traveler; "" when nobody. */
  location: CharacterKey | ''
  lock: boolean
}

export interface GoodSubstat {
  key: string
  value: number
  initialValue: number
}

export interface GoodArtifact {
  setKey: GoodKey
  slotKey: 'flower' | 'plume' | 'sands' | 'goblet' | 'circlet'
  level: number
  rarity: number
  mainStatKey: string
  location: CharacterKey | ''
  lock: boolean
  substats: GoodSubstat[]
  totalRolls: number
  astralMark: boolean
  /** GOOD's own spelling. */
  elixirCrafted: boolean
  unactivatedSubstats: GoodSubstat[]
}

/**
 * Teyvat.me's roll list on each artifact. Unlike `ItemExtras` it is in every
 * export: files saved or copied, tracker uploads and live sync (a new artifact
 * carries it; a levelled one sends it as a changed field).
 */
export interface ArtifactRolls {
  /**
   * Every substat roll the artifact received, in the game's order: two digits a
   * roll, the line (0-based index into `substats`, which lists each stat at its
   * first roll) and the tier (1 = the lowest value that stat rolls at this
   * rarity, counting up: 1-4 at 3★ to 5★, 1-3 at 2★, 1-2 at 1★). Its length is
   * 2 × `totalRolls`; unactivated substats have no pair. Absent when any roll is
   * unknown to the game data the export used or belongs to another rarity
   * (never a partial list), when the artifact has no rolls, and on every five
   * star the "fake 4th line" option rewrote (any still holding an unactivated
   * substat, +0 to +3).
   * Example: "041221331401133402". Contract gi_rolls v1.
   */
  gi_rolls?: string
}

/** Teyvat.me's additions on every weapon and artifact. Tracker uploads only (a GOOD file for Genshin Optimizer has none). */
export interface ItemExtras {
  /** [shipped] The game's item id. Live sync names items by it. */
  gi_guid?: U64String
  /** [shipped] EXP toward the next level: 0 at a cap or never fed. */
  gi_exp?: number
}

// ── gi_player ───────────────────────────────────────────────────── [shipped]

/** The property snapshot the game sends at login (not followed live, except Mora/Primogems via `materials`). */
export interface GiPlayer {
  /** As the login's reply states it, else from the item guids. (§4.4: a number here, a string in WishImport) */
  uid?: number
  /** Adventure Rank and its EXP toward the next. */
  ar?: number
  arExp?: number
  /** World Level, and the highest the account may pick. */
  wl?: number
  wlLimit?: number
  /** Original Resin at login. (§4.5: also in gi_tasks.resin, with its clock) */
  resin?: number
  storyKeys?: number
  /** In the game's units: 24000 = the 240 it shows. (§4.6) */
  maxStamina?: number
  /** The game data dump commit the GOOD keys came from. */
  gameData?: string
  /** [shipped] The in-game name. */
  nickname?: string
  /** [shipped] The profile's signature; "" when the player set none. */
  signature?: string
  /** [shipped] The name card on the profile: its item id (210001...; the wardrobe's `namecards`). */
  nameCard?: GameId
  /**
   * [shipped] The profile picture as the game sends it. 7.1 sends `id`
   * (ProfilePictureExcelConfigData) and `frameId`; older clients a character
   * (`avatarId`, 10000xxx) and its outfit (`costumeId`).
   */
  profilePicture?: { id?: GameId; avatarId?: GameId; costumeId?: GameId; frameId?: GameId }
  /** [shipped] The birthday set on the profile. */
  birthday?: { month: number; day: number }
}

// ── gi_characters ──────────────────────────────────────────────── [shipped]

export interface GiCharacter {
  /** [shipped] 1–10. The Traveler has none. */
  friendship?: number
  /** [shipped] When the character joined the account. */
  obtainedAt?: UnixSeconds
  /** [shipped] EXP toward the next level: 0 at the ascension cap and past 90. */
  exp?: number
  /** [shipped] Friendship EXP toward the next level: 0 at 10; absent for the Traveler. */
  friendshipExp?: number
}

// ── gi_anecdotes ────────────────────────────────────────────────── [shipped]

export interface GiAnecdotes {
  /** Every anecdote met. Absent = never met, not "not done". */
  anecdotes: Record<IdKey, { state: AnecdoteState; finishCount: number }>
  /** Unlocked area tabs, sorted. */
  unlockedAreas: GameId[]
  /** The reward track: every `target` recorded anecdotes trade for a reward. */
  reward?: { index: number; progress: number; target: number }
  /** The last wish made. */
  wish?: { npcId?: GameId; lastWishTime: UnixSeconds }
}
/** The game's number, inferred from one account: 3 recorded, 2 in progress, 0 idle. (§4.3) */
export type AnecdoteState = 0 | 2 | 3

// ── gi_tasks ───────────────────────────────────────────────────── [shipped]

export interface GiTasks {
  /**
   * [shipped] Today's Daily Commissions. [shipped] `claimed` (1.16.0): Katheryne's reward taken;
   * absent when not known.
   */
  commissions?: { finished: number; total: number; claimed?: boolean }
  /** [shipped] The Spiral Abyss period running; `end` = when the next begins. */
  abyss?: { start: UnixSeconds; end: UnixSeconds; stars: number; maxStars: number }
  /** [shipped] Who is out on an expedition (empty = nobody), soonest done first. */
  expeditions?: {
    /** Absent when the roster wasn't captured. */
    character?: CharacterKey
    id: GameId
    start: UnixSeconds
    hours: number
    doneAt: UnixSeconds
  }[]
  /** [shipped] Serenitea Pot realm currency in the jar. */
  realm?: { value: number; limit: number }
  /** [shipped] Blessing of the Welkin Moon days left. */
  welkin?: { days: number }
  /** [shipped] The weapon banner's Epitomized Path, as the Wish screen last showed it. */
  wishPath?: { weapon: GoodKey; points: number; max: number }
  /** [shipped] Original Resin and when the next comes (one per 8 minutes; absent at 200+). */
  resin?: { value: number; nextAt: UnixSeconds }
  /**
   * [shipped] The weekly bosses' resin discounts: left this week of `limit`; what one costs with the
   * discount and without it. [shipped] `used`: discounts used. An export without `used` (1.13.2 and
   * before) held the count used in `left`: the discounts left there are `limit - left`.
   */
  weeklyBosses?: { left: number; used?: number; limit: number; cost: number; fullCost: number }
  /** [shipped] Adventure Ranks whose reward was claimed (2-60, ascending). */
  arRewards?: number[]
  /**
   * [shipped] When each boss and elite of the Adventurer Handbook respawns, by its Handbook id
   * (InvestigationMonsterConfigData): one time per spot, ascending; a time already past = up now
   * (0: never defeated). No times: the boss is still locked behind its quest.
   */
  respawns?: Record<IdKey, UnixSeconds[]>
  /** [shipped] Login events' calendars by config id: days signed in, days claimed, last sign-in, open/close. */
  signIns?: Record<IdKey, { days: number; claimed: number[]; lastAt: UnixSeconds; start: UnixSeconds; end: UnixSeconds }>
  /**
   * [shipped] (1.16.0) Original Resin spent on one game day: `day` 1 (Monday) to 7 of the game's
   * week, `at` when the game first said this value (the game day `at` falls in is the day it counts).
   */
  resinSpent?: { value: number; day: number; at: UnixSeconds }
  /**
   * (1.17.2) Paimon's Bargains as the game last showed it: sent only when the player opens the shop
   * (and after a purchase there), so its counts are this month's as of `at`. `bought`: anything at
   * all bought there this month. `fates`: the Fates for Masterless Stardust and Starglitter
   * (`item` IntertwinedFate | AcquaintFate, `currency` MasterlessStardust | MasterlessStarglitter,
   * `cost` per Fate, `bought` this month, `limit` a month; absent = no limit).
   */
  bargains?: {
    at: UnixSeconds
    bought: boolean
    fates: { item: GoodKey; currency: GoodKey; cost: number; bought: number; limit?: number }[]
  }
  /**
   * (1.17.24) The Parametric Transformer's recharge: when it was last used and when it is ready again
   * (`readyAt` = `usedAt` + its 166-hour recharge). Every login says it, and so does each use (then
   * sent live). Absent on an account that never used one.
   */
  transformer?: { usedAt: UnixSeconds; readyAt: UnixSeconds }
}

// ── gi_collections ─────────────────────────────────────── [shipped]
// Every part is the game's state at login; a part not captured is absent.

export interface GiCollections {
  /**
   * [shipped] The Radiant Spincrystals in the Serenitea Pot's music list, by
   * item id (141001 = "Radiant Spincrystal 1"), ascending. From the list the
   * game sends at every login; absent while the Pot holds none.
   */
  spincrystals?: GameId[]
  /** [shipped] The Archive's unlocked entries by tab, codex ids ascending. */
  archive?: Partial<
    Record<
      'quests' | 'weapons' | 'livingBeings' | 'materials' | 'books' | 'tutorials' | 'viewpoints' | 'artifacts',
      GameId[]
    >
  >
  /**
   * [shipped] By Living Beings codex id: enemies defeated, creatures captured.
   * Only those with a count; `captured` absent at 0.
   */
  defeats?: Record<IdKey, { defeated: number; captured?: number }>
  /** [shipped] The Adventurer Handbook: its chapters and every target in them. */
  handbook?: {
    chapters: Record<IdKey, Progress>
    /** Keyed by the target's quest id. */
    targets: Record<IdKey, Progress & { chapter: GameId }>
  }
  /** [shipped] Aranara collections, by collection type then id (only type 1 in 7.1). */
  aranara?: Record<IdKey, Record<IdKey, 'none' | 'collectable' | 'collected' | 'finished'>>
  /** [shipped] Genius Invokation TCG. */
  tcg?: {
    /** Cards owned (character cards below 10000, action cards above). */
    cards: Record<IdKey, { count: number; proficiency?: number }>
    /** Saved decks by id; `name` is the player's own text. */
    decks?: Record<IdKey, { name: string; characters: GameId[]; cards: GameId[]; valid: boolean }>
    /** The deck in use. */
    currentDeck?: GameId
    /** [shipped] Challenge levels played (GCGLevelExcelConfigData) → the challenge ids finished in each. */
    levels?: Record<IdKey, GameId[]>
    /** [shipped] Boss challenges unlocked (GCGBossLevelExcelConfigData ids). */
    bosses?: GameId[]
    /** [shipped] The Tavern: by character, the level ids unlocked with them. */
    tavern?: Record<IdKey, GameId[]>
  }
  /** [shipped] Every recipe unlocked → its proficiency (0 when none yet; the most is in the game data). */
  recipes?: Record<IdKey, number>
  /** [shipped] Hangout Events by chapter (101401 = the first). */
  hangouts?: Record<
    IdKey,
    {
      /** Absent when it couldn't be read. */
      state?: 'closed' | 'locked' | 'open' | 'accepted'
      /** By ending (= its reward id): not seen, seen with its reward waiting, or claimed. */
      endings: Record<IdKey, 'locked' | 'unclaimed' | 'claimed'>
      /** Pictures unlocked, ascending, of `picturesTotal`. */
      pictures: GameId[]
      picturesTotal: number
    }
  >
  /** [shipped] Every monster seen (monster ids, ascending; more than the Archive's Living Beings). */
  monstersSeen?: GameId[]
  /** [shipped] Furnishing blueprints learned: the furnishings' item ids, ascending. */
  blueprints?: GameId[]
  /** [shipped] Recipes unlocked, ascending: at the crafting bench (Combine), the blacksmith (Forge), processing (Compound). */
  crafting?: { crafting?: GameId[]; forging?: GameId[]; processing?: GameId[] }
  /** [shipped] The music game's songs by beatmap id: best score (absent if never played) and reward taken. */
  musicGame?: Record<IdKey, { score?: number; claimed: boolean }>
  /** [shipped] Furnishing sets learned (FurnitureSuiteExcelConfigData ids, ascending). */
  furnishingSets?: GameId[]
  /** [shipped] Companions' rewards collected in the Serenitea Pot (HomeWorldEventExcelConfigData ids, ascending). */
  companionRewards?: GameId[]
  /** [shipped] NPCs met (NpcFirstMetExcelConfigData ids, ascending). */
  npcsMet?: GameId[]
  /**
   * [shipped] (1.17.0) Every parent quest touched (MainQuestExcelConfigData ids, ascending, all kinds:
   * Archon, Story, World, Event…), from the login's list: `active` = accepted, not finished
   * (absent when none). Login only: the next login's list replaces it.
   */
  quests?: { finished: GameId[]; active?: GameId[] }
}
export interface Progress {
  progress: number
  total: number
  /** "complete" = done but its reward not taken yet. */
  state: 'open' | 'complete' | 'claimed'
}

// ── gi_wardrobe ──────────────────────────────────────────────────── [shipped]

export interface GiWardrobe {
  /** Owned ids, and who wears which. */
  outfits?: Wardrobe
  /** Wind gliders. */
  gliders?: Wardrobe
  weaponSkins?: Wardrobe
  /** Sprint trails. */
  trails?: Wardrobe
  /** Saved teams by slot; `name` is the player's own text. */
  teams?: Record<IdKey, { name: string; characters: WornBy[] }>
  /** The team slot in use. */
  currentTeam?: GameId
  /**
   * [shipped 1.18.6] Owned namecards: item ids (210001...), ascending, unique.
   * The game sends the list only when the player opens the namecard picker
   * (Profile, edit namecard), so absent means "not seen in this login", never
   * "owns none". An account with fewer than 3 cards is left out. In snapshots,
   * and from 1.18.7 in live sync as the whole list (`gi_wardrobe.namecards`).
   */
  namecards?: GameId[]
}
export interface Wardrobe {
  owned: GameId[]
  worn: Record<WornBy, GameId>
  /** Owned only until then (trial weapon skins). */
  expires?: Record<IdKey, UnixSeconds>
}
/** A character key, the way GOOD's weapon `location` has it: "Traveler" for any Traveler. */
export type WornBy = string

// ── gi_exploration ──────────────────────────────────────────────── [shipped]
// Every part is the game's state at login (or right after it); absent when not captured.
// [shipped] Statues, scenes and explore are left out while the player is in another player's world (co-op).

export interface GiExploration {
  /** Statues of The Seven by city (CityConfigData: 1 Mondstadt, 2 Liyue, 3 Inazuma, ...); level 1 = not yet levelled. */
  statues?: Record<IdKey, { level: number; /** Oculi given toward the next level. */ oculi: number }>
  /** Level by offering (OfferingOpenStateConfigData: Frostbearing Tree, Sacred Sakura, ...); [shipped] 0 = never levelled. */
  offerings?: Record<IdKey, number>
  /**
   * By scene (3 = Teyvat; the other maps have their own ids): the map points
   * unlocked (waypoints, Statues, domains... told apart by the scene's point
   * file) and the map areas revealed.
   */
  scenes?: Record<IdKey, { points: GameId[]; areas: GameId[] }>
  /** Exploration by area (WorldAreaConfigData), in the game's raw points; % = points / the area's total. */
  explore?: Record<IdKey, number>
  /** Reputation level by city (Mondstadt to Fontaine); [shipped] 0 = not started. */
  reputation?: Record<IdKey, number>
  /** [shipped] Domains whose first-clear reward was taken (DungeonEntryExcelConfigData ids, ascending). */
  domainsCleared?: GameId[]
  /** [shipped] Natlan's tribal chapters by TribalQuestChapterExcelConfigData id. */
  tribalChapters?: Record<
    IdKey,
    { state: 'notOpen' | 'locked' | 'open' | 'finished'; /** When it started (absent before). */ startedAt?: UnixSeconds }
  >
}

// ── gi_endgame ──────────────────────────────────────────────────────────────
// Each part as the game last sent it: the Theater's state at every login (and when the
// Theater is opened), the Stygian records when its menu is opened. Absent when not captured.

export interface GiEndgame {
  theater?: GiTheater
  stygian?: GiStygian
  /** The Spiral Abyss's record book, as listed when its Challenge Summary opens (Capture 1.17.21+). */
  abyss?: GiAbyssBook
}

export interface GiAbyssBook {
  /** One per period played, oldest first (the game keeps the last two years). */
  periods: GiAbyssRecord[]
}

export interface GiAbyssRecord {
  /** TowerScheduleExcelConfigData.scheduleId (the period). */
  season: GameId
  /** The deepest descent: floor (9-12) and chamber (1-3). */
  floor: number
  chamber: number
  /** Stars earned that period (36 at a full clear). */
  stars: number
  /** Most Defeats. Each figure is absent when the game sent it empty, or when the message's field layout is not one Capture knows the labels of (every version renumbers them). */
  defeats?: GiFigure
  /** Strongest Single Strike. */
  strike?: GiFigure
  /** Most Damage Taken. */
  damageTaken?: GiFigure
  /** Elemental Skills Unleashed. */
  skills?: GiFigure
  /** Elemental Bursts Unleashed. */
  bursts?: GiFigure
  /** The characters the game lists as picked that period (the four most used), with how often. */
  picked: { key: string; times: number }[]
}

export interface GiTheater {
  /** The season running: RoleCombatScheduleExcelConfigData.scheduleId. */
  season: GameId
  /** The difficulty chosen this season (RoleCombatDifficultyExcelConfigData.difficultyId); absent until chosen. */
  difficulty?: GameId
  /** That row's difficultyLevel: 1 Easy, 2 Normal, 3 Hard, 4 Visionary, 5 Lunar Mode; absent when the game data lacks the row. */
  level?: 1 | 2 | 3 | 4 | 5
  /** Acts cleared this season (the game records them once the run is over; 0 before, and in a season not entered). */
  acts: number
  /** Star Challenge Stellas earned this season (Capture 1.17.19+; absent when they could not be told from the message). */
  stars?: number
  /** Stars the difficulty offers: its acts plus the hardest difficulty's extra bouts (Capture 1.17.19+, when the game data knows the row). */
  maxStars?: number
  /** The acts whose star was earned, ascending (with `stars`; the extra bouts' stars count in `stars` only). */
  starredActs?: number[]
  /**
   * The Lunar Arcana cards held (Capture 1.17.31+): card number → copies held. The number is the
   * card's place in RoleCombatTarotCardExcelConfigData, its Roman numeral and its icon
   * UI_RoleCombat_Tarot_NN (1 The Magician … 22 The Fool). `{}` when none are held; absent when the
   * game's message did not carry the list clearly.
   */
  arcana?: Record<string, number>
}

export interface GiStygian {
  /** One per season played and run kind (solo, co-op), oldest first. */
  records: GiStygianRecord[]
}

export interface GiStygianRecord {
  /** LeyLineChallengeExcelConfigData.scheduleId. */
  season: GameId
  /** 1-6. */
  difficulty: number
  /** When the record was set. */
  at: UnixSeconds
  /** A co-op run. Other players' UIDs are never exported; since 1.17.20 their position, picture, nickname and characters are (`players`). */
  coop: boolean
  /** The bosses, in the game's order. */
  fights: GiStygianFight[]
  /** A co-op run's players by position (Capture 1.17.20+; absent on solo records and when the list did not read). */
  players?: GiStygianPlayer[]
}

export interface GiStygianPlayer {
  /** The position, 1-4: the game's 1P-4P. */
  p: number
  /** The account's own place in the run. */
  self: boolean
  /** ProfilePictureExcelConfigData.id. */
  picture?: GameId
  /** The in-game name, as the game's record screen shows it. */
  nickname?: string
}

export interface GiStygianPlayerTeam {
  /** The player's position (`GiStygianPlayer.p`; 1 in a solo run). */
  p: number
  /** Their characters in the fight, as the record holds them. */
  team: GiStygianMember[]
}

export interface GiStygianMember {
  /** GOOD character key. */
  key: string
  /** The level when the record was set (absent when the message did not tell the field apart). */
  level?: number
  /** The constellation when the record was set, 0-6 (absent when the message did not tell it apart: a message with no C0 character anywhere). */
  constellation?: number
}

export interface GiStygianFight {
  /** Seconds; 0 when not finished. */
  time: number
  done: boolean
  /** The account's own team, as GOOD character keys ("Traveler" for any Traveler). */
  team: string[]
  /** The strongest single strike of the fight, when the game sent the figures. */
  strike?: GiFigure
  /** The highest total damage dealt by one character. */
  damage?: GiFigure
  /** Every player's characters by position, with the record's own level and constellation (Capture 1.17.20+; absent when the record's player list did not read). */
  players?: GiStygianPlayerTeam[]
}

export interface GiFigure {
  value: number
  /** The character (GOOD key); absent when the game names two characters for the fight's two figures and cannot say which is which. */
  by?: string
}

// ── gi_capture ──────────────────────────────────────────────────── [shipped]

export interface GiCapture {
  v: 1
  /**
   * `logout`: the game login ended with its live journal open. A tracker whose answers carry
   * `upload.finalBatch` gets a final batch instead (`LeylineDelta.end`); it still gets the logout
   * snapshot when a part no batch carries changed during the login (achievement progress,
   * exploration, the Serenitea Pot, collections other than the quests, the wardrobe other than
   * the teams and the namecards, `gi_player.gameData`, an item without a `gi_guid`, a key no batch path names) or
   * when it refused the final batch. It also still gets the logout snapshot when Capture cannot
   * tell what changed (a session resumed from a hand-over without that record), when the final
   * batch would be too large, when the account UID is unknown, and when endgame records
   * (`gi_endgame`) were not confirmed stored by an upload made after their last change (an attach
   * or a snapshot). Every other tracker gets the logout snapshot, as before.
   */
  reason: 'login' | 'world' | 'manual' | 'collapse' | 'logout' | 'resync' | 'change'
  /** This game login's id: 16+ of [A-Za-z0-9_-]. */
  session: string
  /** 1 = the login's first world, then each later full send in the same connection. */
  world: number
  /** The live journal this snapshot ends. */
  journal: { seq: number }
}

// ═════════════════════════════════════════════════════════════════════════════
// 1b. Attach: the endgame parts for this login's snapshot                [1.17.21]
//     POST <api>/irminsul/attach (Bearer or x-import-key)
// ═════════════════════════════════════════════════════════════════════════════

/**
 * The endgame parts the game sends only when a screen is opened, after the
 * login's snapshot (the Stygian records, the Spiral Abyss record book, the
 * Theater's state after a run): sent once per change, a few KB. The tracker
 * replaces each part present in this login's newest snapshot (its
 * `gi_capture.session` = `session`) and keeps the rest; 404 (no snapshot
 * yet) and 409 (another login's snapshot) are dropped, the next login's
 * snapshot carries the data; 429 / 5xx / no answer are retried with backoff.
 */
export interface LeylineAttach {
  v: 1
  uid: number
  /** The login's session id (`GiCapture.session`). */
  session: string
  gi_endgame: GiEndgame
}

// ═════════════════════════════════════════════════════════════════════════════
// 1c. Chest send: chests opened just now                                 [1.18.10]
//     POST <api>/irminsul/chests (Bearer or x-import-key), plain JSON
// ═════════════════════════════════════════════════════════════════════════════

/**
 * Sent as soon as a chest is opened in the player's own world (no spacing, one request at a
 * time), only to a tracker whose verify-key, whoami or import answer carries
 * `upload: { liveChests: true }`, only with live sync on and the Chests switch on. `gi_chests`
 * holds the entries new or changed since the last chest send the tracker answered 2xx, in the
 * snapshot's own tuples: the opened chest (with its drops), and the chests seen since, which ride
 * along and never cause a send. An entry may come again (a resend after no answer, and every
 * later snapshot repeats it in its whole lists): storing it must be idempotent. Not part of the
 * live journal: no base, no seq, nothing counted in a batch's `changes` or `sum`.
 * Nothing is sent within 15 seconds of entering a scene unless the game already named the
 * world's owner, so a chest of another player's world never goes.
 * Answers: 2xx = stored; 429 / 5xx / no answer = sent again with backoff (15 s doubling to
 * 2 min) with whatever was opened since; 404 / 405 with no error code = no such route, no more chest sends this
 * run; anything else = dropped, the next snapshot carries the chests (a 404 with the tracker's own
 * error code, `no_account`: the UID has no account until its first snapshot, is one of these).
 */
export interface LeylineChests {
  v: 1
  /** The account's UID, left out when the account numbers are not shared to one chosen account. */
  uid?: number
  /** The login's session id (`GiCapture.session`). */
  session: string
  /** [1.18.11] Left out when only world objects are news (only to a tracker that takes them). */
  gi_chests?: GiChests
  /**
   * [1.18.11] Only to a tracker whose answers carry `upload: { liveObjects: true }`, with the
   * Puzzles and Seelie switch on: the objects new or changed since the last stored chest send, in
   * the snapshot's own tuples. An object whose state changed in view (a puzzle solved, a Seelie
   * brought home) starts a send at once; objects only seen start one at most every 60 seconds,
   * and any chest send carries them. Idempotent like the chests: an entry may come again.
   */
  gi_objects?: GiObjects
}

// ═════════════════════════════════════════════════════════════════════════════
// 2. The Leyline delta: live sync's changes since the newest snapshot   [shipped]
//    POST <api>/irminsul/changes
// ═════════════════════════════════════════════════════════════════════════════

export interface LeylineDelta {
  /** The wire value, kept from before the format had its name. */
  format: 'GOOD-X-delta'
  v: 1
  uid: number
  /** = gi_capture.session of the snapshot this journal follows. */
  session: string
  /** 1, 2, 3 … within the journal. */
  seq: number
  /** The `live.base` the tracker answered that snapshot with. */
  base: string
  /** The capture's clock when the delta was built. */
  at: UnixMs
  /** At most 2000 changes, 512 KB. Each is an absolute value, so re-applying is harmless. */
  changes: DeltaChange[]
  /** [shipped] The whole account's totals after this delta, for the tracker's charts. */
  sum?: DeltaSum
  /**
   * The journal's last batch: the game login it follows ended (the game closed, a relogin, an
   * alt swap, a reconnect), and this closes the journal in place of the logout snapshot. It holds
   * what was not sent yet, possibly no change at all. Sent only to a tracker whose answers
   * (verify-key, whoami, an import's) carry `upload.finalBatch: true`; absent otherwise, never
   * `false`.
   */
  end?: true
}

/** Counts over the whole account once the delta is applied, like a snapshot's summary. */
export interface DeltaSum {
  characters: number
  weapons: number
  artifacts: number
  /** Keys in `materials`. */
  materials: number
  mora: number
  primogem: number
  /** Unlocked, unequipped 3★ artifacts. */
  artifact3: number
  /** Unlocked, unequipped 4★ artifacts. */
  artifact4: number
}

/**
 * Paths, each part a string:
 *   materials.<key>                                   count; del = gone
 *   characters.<key>                                  add a whole GoodCharacter; del
 *   characters.<key>.level|ascension|constellation    number
 *   characters.<key>.talent.auto|skill|burst          number
 *   weapons.<guid> / artifacts.<guid>                 add a whole item; del (hint {rarity})
 *   weapons.<guid>.<field> / artifacts.<guid>.<field> that field's value (gi_exp and gi_rolls included);
 *                                                     del of a field drops it (gi_rolls)
 *   gi_player.<field>                                 that field's value, any GiPlayer field:
 *                                                     nickname, signature and gameData are strings,
 *                                                     profilePicture and birthday objects, the rest
 *                                                     numbers
 *   gi_characters.<key>.<field>                       number; del of the entry drops it
 *   achievements.<id>                                 finish time (0 = done, time unknown); del
 *   anecdotes.<id>                                    {state, finishCount}; del
 *   gi_anecdotes.unlockedAreas|reward|wish            that value; del
 *   gi_tasks.<part>                                   that part whole; del
 *   gi_wardrobe.teams|currentTeam                     the saved teams whole / the slot in use; del
 *   gi_wardrobe.namecards                             the owned namecards whole (1.18.7); del
 *   quests.<id>                                       a parent quest: 1 finished, 0 accepted; del
 * Unknown paths are ignored, never an error.
 */
export type DeltaChange =
  | ['set', string[], unknown]
  | ['add', string[], Record<string, unknown>]
  | ['del', string[]]
  | ['del', string[], Record<string, unknown>]

// ═════════════════════════════════════════════════════════════════════════════
// 3. Wish history sync   [shipped]
//    GET  <api>/wishes/cursor  → WishCursor
//    POST <api>/wishes/import  ← WishImport
// ═════════════════════════════════════════════════════════════════════════════

/** The wish history API's own banner codes ("400" = the second character banner). */
export type GachaType = '100' | '200' | '301' | '302' | '400' | '500'

export interface WishImport {
  /** (§4.4: a string here, a number in gi_player / LeylineDelta) */
  uid: string
  region: string
  lang: string
  /** The account server's UTC offset in hours. */
  timezone: number
  /** Records as the wish history API gives them, strings throughout. (§4.2) */
  records: {
    id: string
    gacha_type: GachaType
    /** "YYYY-MM-DD HH:MM:SS" on the server's clock. */
    time: string
    name: string
    item_type: string
    rank_type: '3' | '4' | '5'
    item_id: string
  }[]
}

export interface WishCursor {
  uid: string
  accountId: number
  /** The newest record id stored per banner, and its time ("YYYY-MM-DD HH:MM:SS"). */
  newest: Partial<Record<'301' | '302' | '500' | '200' | '100', string | null>>
  newestTime: Partial<Record<'301' | '302' | '500' | '200' | '100', string | null>>
}

/**
 * [unreleased] POST <api>/wishes/live: wishes as the game's reply told them, seconds after they
 * were made. Sent only to a tracker whose answers say `upload.liveWishes: true`. The official
 * history (WishImport) replaces them. At most 200 a request, oldest first; sending one again is
 * harmless.
 */
export interface LiveWishes {
  uid: string
  wishes: {
    /** The server's clock. */
    time: UnixSeconds
    gacha_type: 100 | 200 | 301 | 302 | 400 | 500
    /** 1 or 10 character and weapon ids, in the reply's order. */
    items: GameId[]
    /**
     * 301 and 400 only: whether the wish was Capturing Radiance (a ten-pull does not say which
     * 5-star). Left out when Capture does not know this game version's flag.
     */
    radiance?: boolean
  }[]
}

// ═════════════════════════════════════════════════════════════════════════════
// 4. Known quirks: kept as they are, since installed apps and stored data rely on them
// ═════════════════════════════════════════════════════════════════════════════
//
// 4.1 Achievements are two keys: `gi_achievements` (ids) + `gi_achievement_times`
//     (id → time). One `gi_achievements_v2: Record<IdKey, UnixSeconds | 0>` would say both.
// 4.2 Wish sync keeps the wish API's snake_case strings (`gacha_type`, "5") instead of
//     our camelCase numbers. Deliberate: records pass through byte for byte, UIGF-style.
// 4.3 Anecdote `state` is the game's number (0/2/3); new parts use strings ('open'…).
// 4.4 The UID is a number in gi_player and LeylineDelta, a string in the wish payloads.
// 4.5 Resin is in two places: gi_player.resin (at login) and gi_tasks.resin (with its clock).
// 4.6 gi_player.maxStamina is in the game's units (24000), not what it shows (240).
// 4.7 Times: GOOD's `timestamp` and LeylineDelta.at are milliseconds; everything else is
//     seconds; wish times are server-clock strings.
// 4.8 `location` is "" for nobody (GOOD's rule) where our own parts leave a field out.
// 4.10 EXP (gi_exp, exp, friendshipExp) is written as 0 when the game sends 0;
//      most other parts leave a 0 out.
// 4.9 gi_tasks.expeditions is a list (sorted by doneAt) though each has a unique id;
//     by the Record rule it would be Record<IdKey, {...}>.

// ── gi_chests ────────────────────────────────────────────────── [1.18.8]

/**
 * Contract v1. Each list is left out when empty, never `[]`. A chest is in one list at most.
 * Only gadgets whose GadgetExcel name matches
 * `^SceneObj_(Ticket_|Essence)?Chest_(Default|Locked|Bramble|Frozen|Rock|DefaultFollowMove)_Lv(\d)`.
 * Nothing is recorded in another player's world. At most 5,000 `seen` and 2,000 `opened`.
 */
export interface GiChests {
  /** Chests that appeared this login and were still closed when this file was made; by scene, group, config. */
  seen?: ChestSeen[]
  /** Chests opened in the player's own world this login while Capture ran; oldest first (time, group, config). */
  opened?: ChestOpened[]
}
/**
 * `[scene, group, config, tier, x, y, z, state, gadget?, ...later fields]`. A tuple may grow: read the
 * first 8 numbers and ignore the rest; fewer than 8 is invalid. An element of a type a reader does not
 * expect is skipped, never a reason to drop the tuple or the list.
 * - scene: the scene id (3 Teyvat, 5, 6, 7, 11, 101…), 0 when Capture does not know it. Every seen
 *   chest of a group an opening named takes that opening's scene.
 * - group, config: the chest's identity (positive integers below 2^31).
 * - tier: 1-5 from the gadget's name (`…_Lv1`..`_Lv5`: Common, Exquisite, Precious, Luxurious, Lv5).
 *   It is the model's level, not always the reward tier (Remarkable chests use an Lv4 model).
 * - x, y, z: the gadget's position in game units, rounded to 2 decimals (y is height).
 * - state: the gadget state last seen: 0 closed, 101 locked, others as sent (103, 104). Never 102.
 * - gadget (addition 1, element 9): the chest's gadget id, its model.
 */
export type ChestSeen = number[]
/**
 * `[scene, group, config, tier, x, y, z, time, gadget?, drops?, ...later fields]`.
 * - time: whole unix seconds of the opening, from the opening packet's header (`sent_ms`), else its
 *   capture time.
 * - gadget (addition 1, element 9): as in {@link ChestSeen}.
 * - drops (addition 1, element 10): what the opening gave, `[id1, count1, id2, count2, …]`: one pair per
 *   item id (counts summed, by item id, at most 32 pairs). The items that appeared on the ground naming
 *   this chest as their owner, plus the direct credits (Mora, Primogems, sigils) the server announced
 *   for opening a chest within a second of it (since the previous opening). Equipment is one pair per
 *   item id with the number of pieces. Absent when unknown, never `[]`. On a game version Capture does
 *   not know the credits' reason for, only the ground drops are listed (they can look complete without
 *   being so). A malformed array is ignored as a whole.
 */
export type ChestOpened = (number | number[])[]

// ── gi_objects ───────────────────────────────────────────────── [1.18.11]

/**
 * Contract v1. `seen` is left out when empty, never `[]`; by scene, group, config; at most 4,000.
 * Only gadgets whose GadgetExcel name is one of these families: Seelie courts
 * (`…Gear_Other_Lamp_Post…`), elemental monuments (`…Gear_Operator_<Element>Tablet…`), torch
 * puzzle bases, `Desert_HourGlass`, challenge starters, rock piles and sand piles. Capture sends
 * what the game said and no verdict: whether a state means "done" is the reader's rule per
 * gadget. Nothing is recorded in another player's world. A new login starts the list empty, so
 * an object absent from it was not seen this login, never "gone" or "done".
 */
export interface GiObjects {
  seen?: ObjectSeen[]
}
/**
 * `[scene, group, config, gadget, x, y, z, state, time, family, ...later fields]`. A tuple may
 * grow: read the first 10 numbers and ignore the rest; fewer than 10 is invalid.
 * - scene: the scene id (3 Teyvat…), 0 when Capture does not know it.
 * - group, config: the object's identity (positive integers below 2^31).
 * - gadget: its gadget id (GadgetExcelConfigData).
 * - x, y, z: its position in game units, rounded to 2 decimals (y is height).
 * - state: the gadget state the game last sent, as sent (0 when the game left it out). Seen on
 *   7.2: a Seelie court 0 empty / 201 Seelie on its way / 203 home; a monument 0 unlit / 201 lit /
 *   202 locked (monuments of an unsolved puzzle go back to 0); an hourglass 0 / 201, 202 steps /
 *   203 done; a rock or sand pile always 0 (it is gone once broken, so present = not done).
 * - time: whole unix seconds when Capture first saw the object in this state this login, or when
 *   the game announced the change.
 * - family: what the object is: 1 Seelie court, 2 elemental monument, 3 torch puzzle, 4 desert
 *   hourglass, 5 time trial starter, 6 rock pile, 7 sand pile. Numbers are only appended; ignore
 *   a family you do not know.
 */
export type ObjectSeen = number[]

// ── gi_off ──────────────────────────────────────────────────────── [1.18]

/** A part a tracker upload can leave out. Names are only ever appended. */
export type GiOffPart =
  /** With gi_characters (friendship, when obtained, character EXP). */
  | 'characters'
  | 'weapons'
  | 'artifacts'
  | 'materials'
  /** gi_player: nickname, signature, birthday, nameCard, profilePicture. */
  | 'gi_player.profile'
  /** gi_player: everything else; also gi_tasks.resin, gi_tasks.resinSpent
   *  and materials.OriginalResin. */
  | 'gi_player.numbers'
  /** With gi_achievement_times, gi_achievement_progress and gi_achievement_counts. */
  | 'gi_achievements'
  | 'gi_anecdotes'
  | 'gi_tasks'
  | 'gi_endgame'
  | 'gi_exploration'
  | 'gi_collections'
  | 'gi_wardrobe'
  /** Also gi_tasks.realm and materials.RealmCurrency. */
  | 'gi_teapot'
  | 'gi_events'
  | 'gi_miliastra'
  /** [1.18.8] On by default; a user can switch it off. */
  | 'gi_chests'
  /** [1.18.11] On by default; a user can switch it off. */
  | 'gi_objects'
