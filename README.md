<p align="center">
  <a href="https://github.com/tawan475/teyvat.me-capture/releases/latest">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://gi-cdn.ley-courier.workers.dev/readme/banner-dark.webp">
      <img alt="Teyvat.me Capture: capture your Genshin account while you play. Windows, Linux, macOS and Android." src="https://gi-cdn.ley-courier.workers.dev/readme/banner-light.webp" width="100%">
    </picture>
  </a>
</p>

# <img alt="" src="https://gi-cdn.ley-courier.workers.dev/readme/icon.webp" width="36" align="top"> Teyvat.me Capture

<p align="center">
  <a href="https://github.com/tawan475/teyvat.me-capture/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/tawan475/teyvat.me-capture?label=release&color=6366f1"></a>
  <a href="https://github.com/tawan475/teyvat.me-capture/actions/workflows/rust.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/tawan475/teyvat.me-capture/rust.yml?branch=develop&label=CI"></a>
  <a href="LICENSE"><img alt="MIT licence" src="https://img.shields.io/github/license/tawan475/teyvat.me-capture?color=6366f1"></a>
  <img alt="Windows · Linux · macOS · Android" src="https://img.shields.io/badge/platforms-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS%20%C2%B7%20Android-334155">
  <a href="https://teyvat.me"><img alt="Tracker: teyvat.me" src="https://img.shields.io/badge/tracker-teyvat.me-f59e0b"></a>
</p>

<p align="center">
  <a href="https://github.com/tawan475/teyvat.me-capture/releases/latest"><img alt="Download" src="https://gi-cdn.ley-courier.workers.dev/readme/btn-download.webp" height="44"></a>&nbsp;
  <a href="https://teyvat.me"><img alt="teyvat.me" src="https://gi-cdn.ley-courier.workers.dev/readme/btn-teyvatme.webp" height="44"></a>
</p>

> [!NOTE]
> **Unofficial fan project.** Teyvat.me is not affiliated with or endorsed by HoYoverse. Genshin Impact and the names from its world belong to HoYoverse, and none of its logos or art ship here.

Reads your Genshin Impact account (characters, weapons, artifacts, materials,
achievements and wish history) from the game's own network traffic while you
play, and saves it as [Leyline](https://teyvat.me/developers) JSON, the Teyvat record
format: GOOD, plus everything else your account holds. A Leyline file is a
[GOOD](https://frzyc.github.io/genshin-optimizer/#/doc) file, so Genshin
Optimizer and most other tools read it. No account or sign-in needed;
[teyvat.me](https://teyvat.me), the tracker website, is optional.

> [!IMPORTANT]
> Start it **before** the game connects: it is packet capture, not screen
> reading, and needs the login that carries the session key.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://gi-cdn.ley-courier.workers.dev/readme/app-dark.webp">
    <img alt="Teyvat.me Capture after a capture: account counts, today's resin and tasks, export and wish history" src="https://gi-cdn.ley-courier.workers.dev/readme/app-light.webp" width="100%">
  </picture>
</p>

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://gi-cdn.ley-courier.workers.dev/readme/steps-dark.webp">
  <img alt="1. Start the app before Genshin. 2. Enter the world: the status turns to Data decrypting. 3. Save GOOD JSON, copy the wish URL, or send it to teyvat.me." src="https://gi-cdn.ley-courier.workers.dev/readme/steps-light.webp" width="100%">
</picture>

<details>
<summary><b>Step by step</b></summary>

1. Start Teyvat.me Capture. On Windows, accept the administrator prompt.
2. Start Genshin and enter the world. The status goes **Capture → Open
   Genshin → Enter world**, then says **Data decrypting**.
3. **Save Leyline JSON** (or **Copy**) and import it in Genshin Optimizer or
   any tool that reads GOOD. Turn on **Auto-export** to write a file after every
   capture.
4. For wish history, open **Wish → History** in game once per login. Then copy
   the wish URL for paimon.moe or StarDB, or save the history as UIGF.
5. Optional: connect [teyvat.me](https://teyvat.me) under **Destinations** to
   upload each capture and sync changes live.

If Genshin was already in the world when Teyvat.me started, it says
**Launch missed**: go back to the title screen and enter again, or restart the
game. The one exception is Teyvat.me's own restart: when it closes cleanly
while a session is being captured (an update's restart, closing the window,
Quit), it keeps the running session in its data folder and picks it up again
if started within two minutes, so no new login is needed. A crash keeps
nothing.

</details>

**Is it safe?** Teyvat.me only reads. It never sends anything to the game or
changes its files, and your data goes nowhere unless you choose a destination.
Like every tool of this kind, it is used at your own risk.

**Bilibili server:** expected to work, but not yet tested by us.

## What it does

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://gi-cdn.ley-courier.workers.dev/readme/features-dark.webp">
  <img alt="Reads the game's traffic · GOOD JSON export · Wish history · Today at a glance · Live sync · Only reads" src="https://gi-cdn.ley-courier.workers.dev/readme/features-light.webp" width="100%">
</picture>

## Download

From the [latest release](https://github.com/tawan475/teyvat.me-capture/releases/latest):

| Platform | File | Notes |
|---|---|---|
| Windows 10/11 | `teyvatme-windows.exe` | Uses Windows' built-in packet capture (pktmon). Asks for administrator rights. |
| Windows with Npcap | `teyvatme-windows-pcap.exe` | Only if you already use [Npcap](https://npcap.com) and prefer it. |
| Linux x86_64 | `teyvatme-linux-x86_64.tar.gz` | Needs packet-capture rights (root, or `cap_net_raw` on the binary). |
| macOS (Apple silicon) | `Teyvatme-macos-arm64.app.tar.gz` | Asks once for access to `/dev/bpf`. |
| Android 10+ | `teyvatme-android.apk` | A local VPN that sees only Genshin's traffic. Allow installing from your browser or file manager. |

`SHA256SUMS.txt` lists every file's checksum, and `SHA256SUMS.txt.minisig` is
the project's [minisign](https://jedisct1.github.io/minisign/) signature over
that list (from 1.18.0 on). The apps update themselves from this page and
install a download only when both checks pass. To check a download by hand
(the public key is also `UPDATE_KEYS` in
[`crates/core/src/verify.rs`](crates/core/src/verify.rs)):

```
minisign -Vm SHA256SUMS.txt -P RWRcXLSnVldopL8tuyDx/JECEMOE+3plsO4wUWOSdc1WVf3TwngzoX+I
sha256sum -c --ignore-missing SHA256SUMS.txt
```

The first line must end with `teyvat.me-capture <the version you downloaded>`.

## For developers

<details>
<summary><b>Layout</b></summary>

| Path | What it is |
|---|---|
| `apps/desktop` | The desktop app (Windows, Linux, macOS): capture, decoding, export, tracker sign-in and uploads, live sync, wish history. Package `teyvatme`, binary `teyvatme`; egui UI with the OS's own window frame and dialogs. |
| `apps/android` | The Android app: a per-app VPN that forwards the game's traffic and decodes it on the phone (Kotlin + Compose, and a Rust native library in `apps/android/native`). |
| `crates/core` | `teyvatme-core`: everything platform-free that both apps share. That is the decode layer from captured frames to account data, the account model, the Leyline export, live sync's deltas and policy, and the capture recordings. |
| `crates/protocol` | `teyvatme-protocol`: KCP, the game's encryption and key recovery, Oodle decompression, and the message matchers. |
| `crates/game-data` | `teyvatme-game-data`: indexes the game data (characters, weapons, artifacts, materials, talents) from the pinned copy in [`game-data/`](game-data/README.md), at build time and run time. |

</details>

<details>
<summary><b>Building</b></summary>

The toolchain is pinned in `rust-toolchain.toml` (a nightly, because of
`rustfmt.toml`). The game data comes from the pinned copy in
[`game-data/`](game-data/README.md): builds need no network.

```sh
cargo run                         # the desktop app (Windows: pktmon backend)
cargo run -- --isolated           # a separate copy: own settings, sign-in and locks
cargo build --features pcap       # with the pcap backend (Npcap SDK on Windows)
python check.py                   # the full local gate: fmt, clippy, tests, builds
python -m unittest discover -p "test_*.py"   # the scripts' tests
```

The Android app's native library builds with
[cargo-ndk](https://github.com/bbqsrc/cargo-ndk) (`apps/android/native`:
`cargo ndk -t arm64-v8a -P 29 build --release`). The Gradle build in
`apps/android` runs that step itself.

The icons come from `apps/desktop/assets/make_icons.py` (Pillow).

</details>

<details>
<summary><b>Releases</b></summary>

Work happens on `develop`. `main` only receives `develop` through a pull
request with every CI check green, and releases are made from `main`:
**Actions → Create Release → Run workflow** on `main`. The version is
`package.version` in `apps/desktop/Cargo.toml` (bump it in the release PR, and
add its section to [`CHANGELOG.md`](CHANGELOG.md)). The workflow builds the
four desktop files and the signed APK (`.github/workflows/android.yml`), lists
their SHA-256 in `SHA256SUMS.txt`, signs that list with minisign
(`SHA256SUMS.txt.minisig`, trusted comment `teyvat.me-capture <version>`) and
publishes the release only once the draft holds every file. A failed run
leaves at most a draft, which the next run deletes.

The signing key (`MINISIGN_SECRET_KEY`, `MINISIGN_PASSWORD`) and the Android
upload key (`ANDROID_KEYSTORE_B64`, `ANDROID_KEYSTORE_PASSWORD`,
`ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`) are secrets of the GitHub
environment `release`, whose deployment branch rule allows only the protected
`main` branch (no reviewers): no other branch or workflow can read them.
Builds on `develop`, and pushes to `main` that are not a release, make an
unsigned APK as a check of the build only. The public keys the apps accept are
`UPDATE_KEYS` in [`crates/core/src/verify.rs`](crates/core/src/verify.rs); a
new key is added there one release before the old one is retired, and the
release workflow refuses to publish a signature none of them verifies.

</details>

<details>
<summary><b>Export format</b></summary>

For people writing a reader: [teyvat.me/developers](https://teyvat.me/developers).

The export format is Leyline, the Teyvat record format: GOOD, plus everything
else your account holds. It is GOOD-compatible: a GOOD file with optional
`gi_*` keys of Teyvat.me's own beside GOOD's. Genshin Optimizer and any GOOD
reader load it and skip the extra keys. The file still says
`"format": "GOOD"`.

What each key holds, which export carries which, and the rules they keep:
[docs/export-format.md](docs/export-format.md); every field typed in
[docs/leyline.d.ts](docs/leyline.d.ts) (also served at
[teyvat.me/developers/leyline.d.ts](https://teyvat.me/developers/leyline.d.ts)). On the developer page:
[keys](https://teyvat.me/developers#keys), [rules](https://teyvat.me/developers#rules), [uploads](https://teyvat.me/developers#upload), and the
[Leyline delta](https://teyvat.me/developers#live) that live sync sends.

</details>

<details>
<summary><b>Contracts with the tracker and with irminsul installs</b></summary>

Some names keep irminsul's spelling on purpose, or must still be read in it:

- **The tracker's API.** That means the `irminsul` OAuth client and token
  audience, the `/api/oauth/irminsul` and `/api/irminsul/{whoami,import,changes}`
  routes, the upload's `irminsul_capture.json` file name, and the
  [`gi_*` keys](https://teyvat.me/developers#keys) of a Leyline file.
- **The file's header.** `format` stays `"GOOD"`. `source` is `"Teyvat.me"`,
  what the app writes since 1.3.0; older builds and irminsul wrote
  `"Irminsul"`. Readers must accept both (the tracker takes it as a label:
  any string up to 64 characters). New in 1.17.2: `leyline`, the Leyline
  version (`1`), on every export and upload; files from before have none.
- **`gi_achievement_counts`** (contract v1, agreed with the tracker
  2026-12-08, from 1.18.9): `{"<achievement id>": count}` for each finished
  achievement the game sent a count for (ids 80000-99999 ascending, count
  1 to 4,294,967,295, at most 5,000, left out when empty). In files and
  uploads like `gi_achievement_progress`, under the `gi_achievements`
  Sharing switch, never in a live batch, and a count moving never causes
  an upload by itself.
- **`gi_chests`** (contract v1, agreed with the tracker 2026-11-30, from
  1.18.8): the chests a login's packets showed in the player's own
  world, `seen` and `opened`, as tuples of at least 8 numbers (addition 1:
  the gadget id after them, and an opened chest's drops). Tracker
  uploads only (never a saved or copied file), never in a live batch, and
  only with its Sharing switch on (`CHESTS_DEFAULT_ON`: on); the
  17th `gi_off` name. Types in [`docs/leyline.d.ts`](docs/leyline.d.ts).
  From 1.18.10 (addition 2) an opened chest also goes at once in a chest
  send, `POST /irminsul/chests` (`LeylineChests`), to a tracker that says
  `upload.liveChests`: the entries new since the last stored send, outside
  the live journal; the snapshots still carry the whole lists.
- **`gi_objects`** (contract v1, from 1.18.11): the puzzle and exploration
  objects a login's packets showed in the player's own world (Seelie
  courts, elemental monuments, torch puzzle bases, hourglasses, challenge
  starters, rock and sand piles), `seen` as tuples of at least 10 numbers
  `[scene, group, config, gadget, x, y, z, state, time, family]` with the
  gadget state as the game sent it and no verdict (shared fixture
  `crates/core/tests/fixtures/gi-objects-fixture.json`). Which gadgets count is the
  pinned game data's `objects` table (`teyvatme_game_data::object_kind`).
  Tracker uploads only, never a saved or copied file, never in a live
  batch, and only with its Sharing switch on (on by default); the 18th
  `gi_off` name. A tracker that says `upload.liveObjects` also gets the
  new and changed ones as `gi_objects` in the chest send
  (`LeylineChests`). A state change in view is read from the game's
  gadget state notify, whose command is learned per login by shape (the
  same command naming two held objects) and never pinned.

</details>

<details>
<summary><b>Coming over from irminsul</b></summary>

The bridge release of irminsul installs Teyvat.me over irminsul's exe. On its
first launch Teyvat.me takes over what irminsul kept on the machine, under its
own names:

| What | irminsul | Teyvat.me | How |
|---|---|---|---|
| Settings (`app.ron`) | app id `Irminsul` | app id `Teyvat.me` | copied, irminsul's kept (`migrate.rs`) |
| Tracker sign-in | credential `irminsul` | credential `teyvatme` | moved on first read (`signin.rs` `MovingStore`) |
| Start on startup | task `Irminsul` | task `Teyvat.me` | moved, keeping "start minimized" (`autostart.rs`) |
| Single instance | `irminsul_app_instance` | `teyvatme_app_instance` | both held, so the two never capture at once |
| Debug data folder | `irminsul-data` | `teyvatme-data` | not moved (debug builds only) |

A saved tracker address of `https://genshin-tracker.475.dev/api` moves to
`https://teyvat.me/api`, and its sign-in moves with it. Logs, crash reports
and packet logs stay with irminsul: they describe its runs.

The bridge release itself (irminsul's updater pointed at this repository) is
still to come.

</details>

## Licence

MIT, see [`LICENSE`](LICENSE). Every source file starts with an SPDX header.
Files that hold code from irminsul, anime-game-data or auto-artifactarium name
the original copyright holder too. The full upstream notices are in
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

## Credits

Teyvat.me stands on the work of:

- Erik Gilling ([konkers](https://github.com/konkers)), who wrote irminsul and
  anime-game-data;
- IceDynamix, hashblen, Julius Kreutz and the auto-artifactarium contributors,
  for the packet decoding Teyvat.me's protocol crate grew from;
- PJK136, emmachase (pktmon), the Genshin Optimizer project and Inventory
  Kamera.

The full list is in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
