# Stream Director

An AI co-host for live streams. Stream Director watches your screen (or several stream windows at once) and your
live chat, decides when your AI host should speak and about what, writes the line with Claude, and has your
[Anam](https://anam.ai) avatar say it in a corner of your OBS scene. It works the same whether OBS is streaming
or recording.

## How it works

```
 OBS output / stream windows ──┐
                               ├─> Director (decides) ──> Claude (writes the line) ──> Overlay page in OBS ──> Anam avatar speaks
 YouTube / Twitch chat ────────┘          ▲                                                    │
                                          └──────────── "finished speaking", your mic ─────────┘
```

- **Desktop app** (Rust + Tauri): control panel, tray icon, keeps running when the window is closed.
- **Overlay page**: served by the app on `127.0.0.1`, added to OBS as a Browser Source. It runs the Anam avatar
  with Anam's own LLM turned off, so the host only says what Stream Director sends.
- **API keys** live in Windows Credential Manager, never in files.

## Presets and algorithms

Each preset combines a style prompt with timing and a decision algorithm:

| Algorithm | Behaviour |
|---|---|
| Screen first | Reacts to changes on screen; answers chat in the gaps (gaming) |
| Chat first | Answers chat; comments on the screen when chat is quiet (just chatting) |
| Balanced | Keeps a set mix of screen and chat turns (film production) |
| Adaptive | Like Balanced, but chat gets more turns the busier it is (browsing & reacting) |
| Feed rotation | Constant commentary rotating across several feeds, bridging chat in (protest multi-view) |

Built-in presets: Just chatting, Browsing & reacting, Film / production, Gaming, Protest multi-view.
All are editable in the app; duplicate one to make your own.

## Session handover

Anam ends every session at the plan's conversation limit (Free 3 min, Starter 5, Explorer 10) and at 2 hours on
every plan. Settings › "Before a session hits its time limit":

- **Auto** (default): asks Anam how many sessions the plan allows at once. 2+ → seamless, 1 → quick restart.
  The session length is guessed from the plan and learned when Anam ends a session; set it manually if needed.
- **Seamless**: ~45 s before the limit the overlay starts the next session hidden behind the live one, then
  cross-fades to it at the next pause between sentences. Falls back to a quick restart if the plan refuses.
- **Quick restart**: restarts at a pause between sentences (a few seconds without the avatar).
- **Off**: reconnects only after the session has ended.

## Build on Windows

1. Install the tools once: Visual Studio C++ Build Tools, Rust (`rustup`), and the Tauri CLI
   (`cargo install tauri-cli --version "^2" --locked`).
2. Double-click `scripts\build.bat`. The installer appears in `target\release\bundle\nsis`.
3. `scripts\run-dev.bat` runs a development build with a console window.

## Set up

1. **Settings › API keys**: Claude (Anthropic) key, Anam key, OBS WebSocket password, optional YouTube Data API key.
2. **Settings › Anam avatar**: your persona ID (from Anam Lab). Optionally a different voice ID, and an avatar with a
   green background for the cut-out look.
3. **OBS setup tab**: copy an overlay URL into an OBS Browser Source and tick *Control audio via OBS*.
4. Start in **Test mode** first: lines only appear in the app and no Anam minutes are used.

## Project layout

```
crates/director-core   engine: decisions, Claude, capture, chat, Anam tokens, local server
src-tauri              desktop app shell (tray, window, commands)
ui                     control panel (plain HTML/CSS/JS)
overlay                OBS overlay page + vendored Anam JS SDK (MIT)
scripts                Windows build scripts
```

## Development

```
cargo test -p director-core      # unit tests + end-to-end flow tests (fake Claude + fake overlay)
python overlay/tests/handover_test.py   # overlay handover logic in a browser (fake Anam SDK)
cargo run -p stream-director     # run the app
```

Development builds read `SD_CLAUDE_URL` and `SD_SECRET_<NAME>` environment variables for tests; release builds ignore them.

## Roadmap

- Kick chat
- Speaking captions overlay
- OBS actions (switch scenes, show lower thirds) triggered by the host
- Per-stream memory saved between streams
- Hotkeys
