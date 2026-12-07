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
      case 'list_mics': return [{name:'Microphone (USB Audio)', is_default:true}, {name:'Headset Mic (Wireless)', is_default:false}];
      case 'test_mic': {
        const cb = window.__listeners['director'];
        for (const l of [0.2, 0.7, 0.5]) cb({payload:{type:'mic_level', level:l, paused:false, device:args.device, test:true}});
        window.__testBar = document.getElementById('micTestBar').style.width;
        return {device: args.device || 'Microphone (USB Audio)', peak: 0.72};
      }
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
    check("Speaking…" in pg.inner_text("#chips"), "Speaking chip while a line plays")
    pg.evaluate("""() => window.__listeners['director']({payload:{type:'status', running:true, quiet:false, preset:'x', dry_run:true,
      overlay_connected:true, avatar_live:false, obs_connected:true, chat_rate_per_min:12, speaking:true, thinking:true}})""")
    chips = pg.inner_text("#chips")
    check("Thinking…" in chips and "Speaking…" not in chips, f"Thinking chip while waiting for Claude ({chips!r})")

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

    # Sliders: values show, help follows the algorithm, saves are numbers.
    pg.select_option("#presetSelect", "browsing"); pg.wait_for_timeout(100)
    check(pg.input_value("#p_change_threshold") == "0.15", f"change slider shows the preset value ({pg.input_value('#p_change_threshold')})")
    check("40% chat" in pg.inner_text("#v_chat_weight"), f"chat share shown as percent ({pg.inner_text('#v_chat_weight')})")
    check("busy chat pushes it up" in pg.inner_text("#h_chat_weight"), "Adaptive explains the moving chat share")
    check(pg.inner_text("#v_pickiness") == "Normal" and "stays quiet only when" in pg.inner_text("#h_pickiness"),
          f"picky about speaking starts at Normal ({pg.inner_text('#v_pickiness')})")
    pg.fill("#p_pickiness", "2"); pg.wait_for_timeout(50)
    check(pg.inner_text("#v_pickiness") == "Reserved" and "lets small or repetitive things pass" in pg.inner_text("#h_pickiness"), "Reserved explained")
    pg.fill("#p_pickiness", "3"); pg.wait_for_timeout(50)
    check(pg.inner_text("#v_pickiness") == "Selective" and "happy to stay quiet" in pg.inner_text("#h_pickiness"), "Selective explained")
    pg.fill("#p_pickiness", "0"); pg.wait_for_timeout(50)
    check(pg.inner_text("#v_pickiness") == "Talkative" and "always says something" in pg.inner_text("#h_pickiness")
          and "Say something after" in pg.inner_text("#h_pickiness"), "Talkative explained")
    check(pg.inner_text("#v_tone") == "Open" and "never announces what it won't talk about" in pg.inner_text("#h_tone"),
          f"topics & tone starts at Open ({pg.inner_text('#v_tone')})")
    pg.fill("#p_tone", "0"); pg.wait_for_timeout(50)
    check(pg.inner_text("#v_tone") == "Family-friendly" and "clean language" in pg.inner_text("#h_tone"), "Family-friendly explained")
    pg.fill("#p_tone", "2"); pg.wait_for_timeout(50)
    check(pg.inner_text("#v_tone") == "Mature (18+)" and "Still no sexual content" in pg.inner_text("#h_tone"), "Mature explained")
    pg.fill("#p_change_threshold", "0.3"); pg.fill("#p_chat_weight", "0.6"); pg.wait_for_timeout(50)
    check("relaxed" in pg.inner_text("#v_change_threshold"), f"change label follows the slider ({pg.inner_text('#v_change_threshold')})")
    check("60% chat" in pg.inner_text("#v_chat_weight"), "chat label follows the slider")
    pg.click("#savePresetBtn"); pg.wait_for_timeout(100)
    check("press Save preset" in pg.inner_text(".saveNote"), "Presets tab explains when changes apply")
    check("for later" in pg.inner_text("#toast"), f"saving a preset that isn't running says so ({pg.inner_text('#toast')!r})")
    saves = [c for c in pg.evaluate("window.__calls") if c[0] == "save_settings"]
    saved = next(x for x in saves[-1][1]["settings"]["presets"] if x["id"] == "browsing")
    check(saved["tone"] == "mature", f"topics & tone saved as a word ({saved['tone']!r})")
    check(saved["pickiness"] == "talkative", f"picky about speaking saved as a word ({saved['pickiness']!r})")
    check(saved["change_threshold"] == 0.3 and saved["chat_weight"] == 0.6,
          f"slider values saved as numbers ({saved['change_threshold']!r}, {saved['chat_weight']!r})")
    pg.select_option("#p_algorithm", "screen_first"); pg.wait_for_timeout(50)
    check("Not used by Screen first" in pg.inner_text("#h_chat_weight"), "Screen first says chat share isn't used")
    check("Only used by Adaptive" in pg.inner_text("#h_chat_busy_rate"), "busy chat explains when it is used")
    pg.select_option("#p_algorithm", "feed_rotation"); pg.wait_for_timeout(50)
    check("Not used by Feed rotation" in pg.inner_text("#h_change_threshold"), "Feed rotation says change isn't used")
    pg.select_option("#presetSelect", settings["active_preset"]); pg.click("#savePresetBtn"); pg.wait_for_timeout(100)
    check("from its next line" in pg.inner_text("#toast"), f"saving the running preset says it applies now ({pg.inner_text('#toast')!r})")
    pg.select_option("#presetSelect", "browsing"); pg.wait_for_timeout(50)  # back to the saved values
    pg.screenshot(path="/tmp/ui_presets_sliders.png", full_page=True)
    pg.click("button[data-tab=settings]"); pg.wait_for_timeout(100)

    # Co-host microphone: pick a mic, test it, pause option off by default.
    opts = pg.evaluate("[...document.querySelectorAll('#micDevice option')].map(o => [o.value, o.textContent])")
    check(opts == [["", "Windows default (Microphone (USB Audio))"], ["Microphone (USB Audio)", "Microphone (USB Audio)"],
                   ["Headset Mic (Wireless)", "Headset Mic (Wireless)"]], f"mic list {opts}")
    check(pg.input_value("#micDevice") == "", "default mic selected at first")
    check(not pg.is_checked("input[name=mic_pause_while_host_talks]"), "pause while the host talks is off by default")
    check("speakers instead of headphones" in pg.inner_text("#tab-settings"), "pause option explains it's for speakers")
    pg.select_option("#micDevice", "Headset Mic (Wireless)")
    pg.click("#testMic"); pg.wait_for_timeout(200)
    check(pg.evaluate("window.__testBar") == "50%", f"test meter moves ({pg.evaluate('window.__testBar')})")
    check('Heard you on "Headset Mic (Wireless)"' in pg.inner_text("#micTestLabel"), pg.inner_text("#micTestLabel"))
    tested = [c for c in pg.evaluate("window.__calls") if c[0] == "test_mic"]
    check(tested and tested[-1][1]["device"] == "Headset Mic (Wireless)", "test uses the chosen (unsaved) mic")
    pg.click("#settingsForm button[type=submit]"); pg.wait_for_timeout(200)
    pg.screenshot(path="/tmp/ui_settings.png", full_page=True)
    saves = [c for c in pg.evaluate("window.__calls") if c[0] == "save_settings"]
    port = saves[-1][1]["settings"]["obs"]["port"]
    check(isinstance(port, int), f"OBS port saved as a number ({port!r})")
    saved = saves[-1][1]["settings"]
    check(saved["mic_device"] == "Headset Mic (Wireless)" and saved["mic_pause_while_host_talks"] is False, "mic choice saved")
    pg.check("input[name=mic_pause_while_host_talks]"); pg.click("#settingsForm button[type=submit]"); pg.wait_for_timeout(200)
    saves = [c for c in pg.evaluate("window.__calls") if c[0] == "save_settings"]
    check(saves[-1][1]["settings"]["mic_pause_while_host_talks"] is True, "pause option saved")
    pg.click("#refreshMics"); pg.wait_for_timeout(100)
    check(pg.input_value("#micDevice") == "Headset Mic (Wireless)", "refreshing the list keeps the choice")

    # Live tab: the mic meter shows the mic in use and when it's paused.
    pg.click("button[data-tab=live]")
    pg.evaluate("""() => window.__listeners['director']({payload:{type:'mic_level', level:0.6, paused:false, device:'Headset Mic (Wireless)', test:false}})""")
    check(pg.is_visible("#micMeter") and "Headset Mic (Wireless)" in pg.inner_text("#micMeter"), "live mic meter shows the mic")
    pg.evaluate("""() => window.__listeners['director']({payload:{type:'mic_level', level:0.1, paused:true, device:'Headset Mic (Wireless)', test:false}})""")
    check("paused while the host talks" in pg.inner_text("#micMeter"), "mic meter says when it's paused")
    pg.screenshot(path="/tmp/ui_live_mic.png")
    pg.click("#liveMic"); pg.wait_for_timeout(150)
    check("Headset Mic (Wireless)" in pg.inner_text("#toast"), f"co-host mic toast names the mic ({pg.inner_text('#toast')!r})")
    check("enable-media-stream" not in pg.inner_text("#toast"), "no OBS start-up flag needed")
    pg.evaluate("""() => window.__listeners['director']({payload:{type:'status', running:false, quiet:false, preset:'', dry_run:true, overlay_connected:false, avatar_live:false, obs_connected:false, chat_rate_per_min:0, speaking:false}})""")
    check(not pg.is_visible("#micMeter"), "mic meter hides when stopped")
    pg.click("button[data-tab=setup]"); pg.wait_for_timeout(300)
    check("Nothing to set up in OBS" in pg.inner_text("#tab-setup"), "OBS setup: co-host mic needs no OBS changes")
    pg.screenshot(path="/tmp/ui_setup.png", full_page=True)
    b.close()

check(not errors, f"no JavaScript errors {errors}")
print("UI TEST " + ("FAILED" if failures else "PASSED"))
sys.exit(1 if failures else 0)
