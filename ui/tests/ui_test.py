"""Checks the app window (ui/) in a headless browser with a fake Tauri backend.

Run from the repo root:  python3 ui/tests/ui_test.py
Needs: pip install playwright && playwright install chromium
Screenshots go to /tmp/ui_*.png. Exits non-zero on any failure or JavaScript error.
"""
import json, pathlib, subprocess, sys
from playwright.sync_api import sync_playwright

ROOT = pathlib.Path(__file__).resolve().parents[2]
settings = json.loads(subprocess.check_output(
    ["cargo", "run", "-q", "-p", "director-core", "--example", "default_settings"], cwd=ROOT))
# A YouTube channel and a Kick channel are set, Twitch is not.
settings.update(youtube_video="@examplechannel", kick_channel="examplechannel", twitch_channel="")

STUB = """
window.__calls = [];
window.__listeners = {};
const S = %s;
window.__TAURI__ = {
  core: { invoke: async (cmd, args) => {
    window.__calls.push([cmd, args]);
    switch (cmd) {
      case 'get_settings': return structuredClone(S);
      case 'status': return {running:false, quiet:false, preset:'Just chatting', dry_run:true, overlay_connected:false,
        avatar_live:false, obs_connected:false, chat_rate_per_min:0, speaking:false};
      case 'secret_status': return {anthropic:true, anam:false, obs_password:false, youtube_api_key:false};
      case 'overlay_url': return 'http://127.0.0.1:47800/overlay?k=abc&look=' + args.look;
      case 'list_windows': return [{title:'Sofia live - YouTube - Brave', app:'brave', width:800, height:450}];
      case 'test_claude': return ['Claude answered', 900];
      case 'check_update': return null;
      default: return null;
    }
  }},
  event: { listen: async (name, cb) => { window.__listeners[name] = cb; } },
  opener: { openPath: async () => {} },
};
""" % json.dumps(settings)

errors, failures = [], []
def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        failures.append(what)

with sync_playwright() as p:
    b = p.chromium.launch()
    pg = b.new_page(viewport={"width": 1200, "height": 800})
    pg.on("pageerror", lambda e: errors.append(str(e)))
    pg.on("console", lambda m: m.type == "error" and errors.append(m.text))
    pg.add_init_script(STUB)
    pg.goto((ROOT / "ui" / "index.html").as_uri())
    pg.wait_for_timeout(500)

    # Live tab: events from the engine render.
    pg.evaluate("""() => {
      const cb = window.__listeners['director'];
      cb({payload:{type:'status', running:true, quiet:false, preset:'Protest multi-view', dry_run:true,
        overlay_connected:true, avatar_live:false, obs_connected:true, chat_rate_per_min:12, speaking:true}});
      cb({payload:{type:'chat', message:{id:1, platform:'twitch', author:'viewer1', text:'is that the parliament?', at:3}}});
      cb({payload:{type:'line', id:'x', source:'bridge', text:'Huge crowd right now', done:true, latency_ms:900}});
      cb({payload:{type:'log', level:'warn', text:'test warning'}});
    }""")
    pg.wait_for_timeout(200)
    pg.screenshot(path="/tmp/ui_live.png")

    # Chat tick boxes: Twitch has no channel, so it's disabled.
    state = pg.evaluate("""() => Object.fromEntries([...document.querySelectorAll('.chatToggles [data-platform]')]
      .map(l => [l.dataset.platform, [l.querySelector('input').checked, l.querySelector('input').disabled]]))""")
    check(state.get("youtube") == [True, False], f"YouTube box on and enabled {state.get('youtube')}")
    check(state.get("twitch", [None, None])[1] is True, f"Twitch box disabled without a channel {state.get('twitch')}")
    check(state.get("kick") == [True, False], f"Kick box on and enabled {state.get('kick')}")
    pg.click(".chatToggles [data-platform=youtube] input")
    pg.wait_for_timeout(200)
    saves = [c for c in pg.evaluate("window.__calls") if c[0] == "save_settings"]
    last = saves[-1][1]["settings"] if saves else {}
    check(last.get("chat_youtube") is False and last.get("youtube_video") == "@examplechannel",
          "unticking YouTube saves chat_youtube=false and keeps the channel")

    # Feeds tab: add a window.
    pg.click("button[data-tab=feeds]"); pg.click("#addWindowBtn"); pg.wait_for_timeout(200)
    pg.click("#windowPicker .win"); pg.click("#saveFeedsBtn"); pg.wait_for_timeout(200)
    pg.screenshot(path="/tmp/ui_feeds.png")
    saves = [c for c in pg.evaluate("window.__calls") if c[0] == "save_settings"]
    check(len(saves[-1][1]["settings"]["feeds"]) == 1, "feed window saved")

    # Presets, Settings, OBS setup tabs.
    pg.click("button[data-tab=presets]"); pg.select_option("#presetSelect", "protest"); pg.wait_for_timeout(100)
    pg.click("#savePresetBtn"); pg.wait_for_timeout(100)
    pg.screenshot(path="/tmp/ui_presets.png")
    pg.click("button[data-tab=settings]"); pg.wait_for_timeout(100)
    pg.click("#settingsForm button[type=submit]"); pg.wait_for_timeout(200)
    pg.screenshot(path="/tmp/ui_settings.png", full_page=True)
    saves = [c for c in pg.evaluate("window.__calls") if c[0] == "save_settings"]
    port = saves[-1][1]["settings"]["obs"]["port"]
    check(isinstance(port, int), f"OBS port saved as a number ({port!r})")
    pg.click("button[data-tab=setup]"); pg.wait_for_timeout(300)
    pg.screenshot(path="/tmp/ui_setup.png", full_page=True)
    b.close()

check(not errors, f"no JavaScript errors {errors}")
print("UI TEST " + ("FAILED" if failures else "PASSED"))
sys.exit(1 if failures else 0)
