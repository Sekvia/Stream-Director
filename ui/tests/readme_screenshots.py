"""Takes the README screenshots of the app window with made-up test data (no real accounts or keys).

Run from the repo root:  python3 ui/tests/readme_screenshots.py
Needs: pip install playwright && playwright install chromium
Writes docs/screenshots/*.png. Uses the same fake Tauri backend idea as ui_test.py.
"""
import json, pathlib, subprocess, sys
from playwright.sync_api import sync_playwright

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = ROOT / "docs" / "screenshots"
OUT.mkdir(parents=True, exist_ok=True)
VERSION = json.loads((ROOT / "src-tauri" / "tauri.conf.json").read_text())["version"]

base = json.loads(subprocess.check_output(
    ["cargo", "run", "-q", "-p", "director-core", "--example", "default_settings"], cwd=ROOT))
base.update(youtube_video="@examplechannel", twitch_channel="examplechannel", kick_channel="examplechannel",
            anam_persona_id="demo-persona-0000", cutout_avatar_id="demo-cutout-0000", dry_run=False,
            mic_mode=True, mic_device="Microphone (USB Audio)")

FEEDS = ["City hall steps", "Main square, north side", "River bridge", "Station forecourt", "Harbour front",
         "Side street by the museum"]
multiview = dict(base, active_preset="protest", feeds=[
    {"id": f"f{i}", "label": label, "enabled": True,
     "kind": {"type": "window", "title_contains": f"Feed {i + 1} - Live"}} for i, label in enumerate(FEEDS)])

STUB = """
window.__listeners = {};
window.__clock = 20 * 3600 + 14 * 60 + 3;
Date.prototype.toLocaleTimeString = function () {
  const t = window.__clock, p = (n) => String(n).padStart(2, '0');
  return `${p(Math.floor(t / 3600))}:${p(Math.floor(t / 60) % 60)}:${p(t % 60)}`;
};
const S = __SETTINGS__;
window.__TAURI__ = {
  core: { invoke: async (cmd, args) => {
    switch (cmd) {
      case 'get_settings': return structuredClone(S);
      case 'status': return {running:false, quiet:false, preset:'', dry_run:false, overlay_connected:false,
        avatar_live:false, obs_connected:false, chat_rate_per_min:0, speaking:false};
      case 'secret_status': return {anthropic:true, anam:true, obs_password:true, youtube_api_key:true};
      case 'overlay_url': return 'http://127.0.0.1:47800/overlay?k=demo1234&look=' + args.look;
      case 'list_windows': return [];
      case 'list_mics': return [{name:'Microphone (USB Audio)', is_default:true}, {name:'Headset Mic (Wireless)', is_default:false}];
      case 'check_update': return null;
      default: return null;
    }
  }},
  event: { listen: async (name, cb) => { window.__listeners[name] = cb; } },
  opener: { openPath: async () => {} },
  app: { getVersion: async () => '__VERSION__' },
};
window.__emit = (events) => { for (const [dt, ev] of events) { window.__clock += dt; window.__listeners['director']({payload: ev}); } };
"""


def chat(i, platform, author, text):
    return {"type": "chat", "message": {"id": i, "platform": platform, "author": author, "text": text, "at": i}}


def line(i, source, text, ms, done=True):
    return {"type": "line", "id": f"l{i}", "source": source, "text": text, "done": done, "latency_ms": ms}


def log(text, level="info"):
    return {"type": "log", "level": level, "text": text}


BROWSING = [
    (0, log("Started with preset Browsing & reacting")),
    (1, log("OBS connected (program scene: Desktop)")),
    (1, log("Twitch: joined #examplechannel")),
    (1, log("Kick: connected to chat")),
    (2, log("YouTube: found the live stream on @examplechannel, reading chat every 10 s")),
    (4, log("Avatar live (10 min sessions, seamless handover)")),
    (2, {"type": "status", "running": True, "quiet": False, "preset": "Browsing & reacting", "dry_run": False,
         "overlay_connected": True, "avatar_live": True, "session_secs_left": 412, "obs_connected": True,
         "chat_rate_per_min": 14, "speaking": True}),
    (1, {"type": "feed_scores", "scores": [{"label": "OBS output", "change": 0.22, "ok": True}]}),
    (0, {"type": "mic_level", "level": 0.55, "paused": False, "device": "Microphone (USB Audio)", "test": False}),
    (3, line(1, "screen", "That headline is doing a lot of work. “Fastest ever”, in one benchmark, at 4K, with the fans screaming.", 820)),
    (4, chat(1, "youtube", "mapleleaf_mike", "wait is that the new GPU review?")),
    (3, chat(2, "twitch", "pixelpanda", "the comment section is already on fire lol")),
    (5, line(2, "chat", "Mapleleaf_mike, it is, and pixelpanda is right: the comments split into proud owners and people quoting the price.", 760)),
    (4, chat(3, "kick", "nordic_nina", "scroll down to the price pls")),
    (2, chat(4, "youtube", "Jonas K", "the 16GB one is way better value")),
    (9, line(3, "chat", "Nordic_nina, the price is further down, and yes, it is the number nobody wanted to see.", 910)),
    (6, chat(5, "twitch", "retro_rick", "first time here, this is fun")),
    (8, line(4, "screen", "Look at that power chart: nearly double the last generation at full load. Budget for a bigger power supply too.", 690)),
    (3, chat(6, "kick", "sam_builds", "how loud is it though")),
    (5, line(5, "chat", "Retro_rick, welcome in! We are picking apart a graphics card review, grab a seat.", 840)),
    (9, line(6, "bridge", "And there is the memory section: 16 gigs on the cheaper card, which is exactly Jonas’s point about value", 730, done=False)),
]

MULTIVIEW = [
    (0, log("Started with preset Protest multi-view")),
    (1, log("Capturing 6 feed windows every 4 s")),
    (1, log("Feed “Side street by the museum”: window not found (minimized or closed?)", "warn")),
    (1, log("Twitch: joined #examplechannel")),
    (2, log("Avatar live (10 min sessions, seamless handover)")),
    (2, {"type": "status", "running": True, "quiet": False, "preset": "Protest multi-view", "dry_run": False,
         "overlay_connected": True, "avatar_live": True, "session_secs_left": 268, "obs_connected": True,
         "chat_rate_per_min": 31, "speaking": True}),
    (1, {"type": "feed_scores", "scores": [
        {"label": FEEDS[0], "change": 0.12, "ok": True}, {"label": FEEDS[1], "change": 0.46, "ok": True},
        {"label": FEEDS[2], "change": 0.07, "ok": True}, {"label": FEEDS[3], "change": 0.29, "ok": True},
        {"label": FEEDS[4], "change": 0.03, "ok": True}, {"label": FEEDS[5], "change": 0, "ok": False}]}),
    (2, line(1, "screen", "Main square, north side: the crowd has pushed right up to the fountain now, flags everywhere.", 780)),
    (2, chat(1, "twitch", "viewer_ola", "how many people are there?")),
    (1, chat(2, "youtube", "Marta", "the bridge feed looks calm")),
    (4, line(2, "bridge", "Marta has it right, the River bridge is calm, just a few cyclists, while the square keeps filling up.", 650)),
    (2, chat(3, "kick", "kasper_dk", "police moving at the station?")),
    (4, line(3, "screen", "Station forecourt: a line of police vans just pulled in along the left side. No movement towards the crowd yet.", 700)),
    (3, chat(4, "twitch", "viewer_ola", "stay safe everyone")),
    (4, line(4, "bridge", "Kasper asked about the station: still just the vans parked, officers standing by them, nobody moving.", 720)),
    (4, line(5, "screen", "Back to City hall steps, where someone with a megaphone is starting a chant", 690, done=False)),
]


def shoot(settings, events, shots):
    errors = []
    with sync_playwright() as p:
        b = p.chromium.launch()
        pg = b.new_page(viewport={"width": 1200, "height": 800})
        pg.on("pageerror", lambda e: errors.append(str(e)))
        pg.add_init_script(STUB.replace("__SETTINGS__", json.dumps(settings)).replace("__VERSION__", VERSION))
        pg.goto((ROOT / "ui" / "index.html").as_uri())
        pg.wait_for_timeout(400)
        pg.evaluate("(ev) => window.__emit(ev)", events)
        pg.wait_for_timeout(200)
        for name, tab, full in shots:
            pg.click(f"button[data-tab={tab}]")
            pg.wait_for_timeout(300)
            pg.screenshot(path=str(OUT / f"{name}.png"), full_page=full)
            print("wrote", OUT / f"{name}.png")
        b.close()
    if errors:
        sys.exit(f"JavaScript errors: {errors}")


shoot(dict(base, active_preset="browsing"), BROWSING,
      [("live", "live", False), ("presets", "presets", False), ("settings", "settings", True),
       ("obs-setup", "setup", False)])
shoot(multiview, MULTIVIEW, [("live-multiview", "live", False), ("feeds", "feeds", False)])
