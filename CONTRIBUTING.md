# Contributing to Stream Director

Thanks for helping! This page is for people who want to change the code, run the tests or make releases.
If you just want to use the app, the [README](README.md) has everything you need.

## Code layout

```
crates/director-core   engine: decisions, Claude, capture, chat, Anam sessions & handover, local overlay server
  examples/            default_settings.rs prints the default settings as JSON (used by the UI tests)
  tests/               end-to-end tests with fake Claude, YouTube and overlay servers
src-tauri              desktop app shell (tray, window, commands, updater); icons/ is generated, see below
ui                     control panel (plain HTML/CSS/JS, no framework) + browser tests in ui/tests
overlay                OBS overlay page + vendored Anam JS SDK (MIT) + browser test in overlay/tests
branding               the logo: original pictures, traced logo.svg, README wordmark, GitHub social preview
docs/screenshots       the README screenshots
scripts                Windows build scripts and the icon generator
```

The engine (`director-core`) has no Tauri dependency, so it builds and tests on Linux, macOS or Windows.
The app itself only runs on Windows.

## Running it

```
cargo run -p stream-director              # run the app
scripts\run-dev.bat                       # development run on Windows, with a console window
scripts\build.bat                         # pull, build, and open the folder with the installer
```

For a first-time Windows build setup, see [Build it yourself](README.md#build-it-yourself-optional) in the README.

## Tests

Run these before you open a pull request (or push to `main`):

```
cargo fmt --all
cargo test -p director-core                 # unit tests + end-to-end flow tests (fake Claude, YouTube, overlay)
cargo clippy --workspace --examples         # should show no warnings
python overlay/tests/handover_test.py       # if overlay/ changed: avatar session handover + co-host mic in a browser (fake Anam SDK)
python ui/tests/ui_test.py                  # if ui/ changed: the control panel with a fake app backend
```

The browser tests need Playwright: `pip install playwright` then `python -m playwright install chromium`.
`ui_test.py` saves screenshots to `/tmp/ui_*.png`; look at them after a visual change.

On Linux you can also check that the Windows app compiles (this is how the project is usually tested from Linux):

```
rustup target add x86_64-pc-windows-gnu
sudo apt-get install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev \
  libssl-dev libdbus-1-dev mingw-w64
cargo check -p stream-director --target x86_64-pc-windows-gnu
```

Development builds read these environment variables, so tests can use fake servers and secrets. Release builds
ignore them.

| Variable | Effect |
| --- | --- |
| `SD_CLAUDE_URL` | Claude Messages endpoint |
| `SD_SECRET_<NAME>` | a secret instead of Windows Credential Manager, e.g. `SD_SECRET_ANTHROPIC_API_KEY` |
| `SD_YOUTUBE_API` | YouTube Data API base URL |
| `SD_YOUTUBE_POLL_MS` | faster YouTube polling for tests |
| `SD_FAKE_MIC=1` | a test tone instead of a real microphone for co-host mode (lets the mic path run on any OS) |

## Adding a decision rule

New decision rules are added as a new `Algorithm` in `crates/director-core/src/config.rs` and a branch in
`crates/director-core/src/algorithm.rs`, which is a pure function with its own tests. If the new rule uses the preset
settings differently, update the help texts in `explainPreset()` in `ui/app.js` and the presets section of the README.

## Screenshots and icons

- **README screenshots**: `python ui/tests/readme_screenshots.py` retakes every picture in `docs/screenshots/` with
  made-up test data. Run it after a visible UI change, and after bumping the version (the Settings picture shows it).
  Never use real channels, names or keys in screenshots.
- **Icons**: `python scripts/make_icons.py` traces `branding/logo-source.png` into `branding/logo.svg` and renders every
  icon (window, taskbar, tray, installer, desktop shortcut and the app header) plus the README wordmark. It needs
  `potrace` and `rsvg-convert` (`apt-get install potrace librsvg2-bin`). For a new logo, replace the two
  `branding/*-source.png` files and run it again.

## Writing for users

Stream Director is used by streamers, not programmers. Text in the app, the README and the changelog should say what
something does, what to click and why, in plain words. When a setting or behaviour changes, update the README too.

In Markdown, put example handles in backticks (`` `@yourchannel` ``): a bare `@name` mentions a real GitHub user.

## Releases (maintainers)

Releases are built by GitHub Actions ([`.github/workflows/release.yml`](.github/workflows/release.yml)) whenever the
app version changes on `main`:

1. Bump the version in `Cargo.toml` (`[workspace.package]`) and `src-tauri/tauri.conf.json`.
2. Add a `## <version>` section at the top of [`CHANGELOG.md`](CHANGELOG.md). It's the "what's new" text users see
   in the app's update banner and on the release page.
3. Push to `main`. A quick check sees that the version has no release yet; a Windows runner then runs the tests,
   builds and signs the installer, and publishes release `v<version>` (creating the tag) with the installer and
   `latest.json` (the manifest the app's updater reads). This takes about 5–7 minutes; don't push again to `main`
   until it has finished. Pushes that don't change the version publish nothing.

Installed copies check for updates when they start and every 6 hours, show a banner, and install with one click.

**Signing**: updates are signed with a private key whose public half is in `src-tauri/tauri.conf.json`
(`plugins.updater.pubkey`). The private key and its password are repository secrets
`TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Keep a backup of both: without them, installed
copies can't verify new updates and users would have to reinstall manually. Never put the key or its password in the
repository. Local builds (`scripts\build.bat`) don't need the key; they just don't produce update files.

Every push to `main` and every pull request also runs the engine tests
([`.github/workflows/ci.yml`](.github/workflows/ci.yml)).

## License

By contributing you agree that your contribution is licensed under the project's [MIT license](LICENSE).
