# Browser test of the overlay session handover logic with a fake Anam SDK.
# Run: pip install playwright && python -m playwright install chromium && python overlay/tests/handover_test.py
import json, time
from playwright.sync_api import sync_playwright

import os
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
MOCK_SDK = r"""
window.__clients = [];
const EV = ['SESSION_READY','VIDEO_PLAY_STARTED','CONNECTION_CLOSED','MESSAGE_STREAM_EVENT_RECEIVED','TALK_STREAM_INTERRUPTED','MESSAGE_DELIVERY_FAILED','MESSAGE_HISTORY_UPDATED','SERVER_WARNING'];
window.anam = {
  AnamEvent: Object.fromEntries(EV.map(e => [e, e])),
  createClient(token, opts) {
    const l = {};
    const c = { token, opts, stopped: false, talks: [], videoId: null,
      addListener(ev, fn) { (l[ev] ||= []).push(fn); },
      emit(ev, ...a) { (l[ev] || []).forEach(f => f(...a)); },
      async streamToVideoElement(id) { c.videoId = id; setTimeout(() => { c.ready = true; c.emit('SESSION_READY', 's'); c.emit('VIDEO_PLAY_STARTED'); }, 50); },
      async stopStreaming() { c.stopped = true; setTimeout(() => c.emit('CONNECTION_CLOSED', 'CONNECTION_CLOSED_CODE_NORMAL'), 10); },
      createTalkMessageStream(id) { if (!c.ready) throw new Error('Failed to start talk message stream: session is not started.'); const s = { id, chunks: [], active: true, isActive() { return this.active; },
        async streamMessageChunk(t) { this.chunks.push(t); }, async endMessage() { this.active = false; } }; c.talks.push(s); return s; },
      interruptPersona() {},
    };
    window.__clients.push(c); return c;
  }
};
"""
token_fail = {"on": False}
received = []
errors = []

def handle(route):
    url = route.request.url
    if "/overlay/anam.js" in url:
        route.fulfill(body=MOCK_SDK, content_type="text/javascript")
    elif "/overlay/overlay.js" in url:
        route.fulfill(path=f"{ROOT}/overlay.js", content_type="text/javascript")
    elif "/api/session-token" in url:
        if token_fail["on"]:
            route.fulfill(status=502, body=json.dumps({"error": "Anam session token failed (429): too many concurrent sessions"}), content_type="application/json")
        else:
            route.fulfill(body=json.dumps({"sessionToken": f"tok{time.time()}"}), content_type="application/json")
    else:
        route.fulfill(path=f"{ROOT}/index.html", content_type="text/html")

with sync_playwright() as p:
    b = p.chromium.launch()
    pg = b.new_page()
    pg.on("pageerror", lambda e: errors.append(str(e)))
    pg.route("http://overlay.test/**", handle)
    server = {}
    def on_ws(ws):
        server["ws"] = ws
        ws.on_message(lambda m: received.append(json.loads(m)))
    pg.route_web_socket("ws://overlay.test/ws**", on_ws)
    pg.goto("http://overlay.test/overlay?k=abc&look=bubble")
    pg.wait_for_timeout(300)

    def cmd(obj, wait=250):
        server["ws"].send(json.dumps(obj)); pg.wait_for_timeout(wait)
    def types(): return [m["type"] for m in received]
    def vis(id): return pg.evaluate(f"!document.getElementById('{id}').classList.contains('hidden')")
    def client(i, expr): return pg.evaluate(f"window.__clients[{i}].{expr}")

    assert types() == ["hello"], types()
    # A line that arrives while the avatar is still starting is skipped, not an error.
    server["ws"].send(json.dumps({"type": "start_session", "mic": False}))
    server["ws"].send(json.dumps({"type": "say_start", "id": "early"}))
    pg.wait_for_timeout(250)
    assert {"type": "speech_done", "id": "early"} in received, received
    assert not any(m["type"] == "error" for m in received), received
    print("0 line before the avatar is live is skipped: ok")
    received.clear()
    cmd({"type": "stop_session"}, 200)
    received.clear()
    pg.evaluate("window.__clients = []")
    cmd({"type": "start_session", "mic": False})
    assert "session_started" in types(), types()
    assert client(0, "videoId") == "avA" and client(0, "opts.disableInputAudio") is True
    assert vis("avA") and not vis("avB")
    cmd({"type": "say_start", "id": "l1"}); cmd({"type": "say_chunk", "id": "l1", "text": "Hi"}); cmd({"type": "say_end", "id": "l1"})
    assert client(0, "talks[0].chunks") == ["Hi"]
    print("1 start + speak: ok")

    received.clear()
    cmd({"type": "prepare_handover", "mic": False}, 300)
    assert types() == ["handover_ready"], types()
    assert client(1, "videoId") == "avB" and not vis("avB") and vis("avA")
    cmd({"type": "commit_handover"}, 1000)
    assert types() == ["handover_ready", "session_started"], types()   # no session_ended from the old one
    assert vis("avB") and not vis("avA") and client(0, "stopped") is True
    cmd({"type": "say_start", "id": "l2"}); cmd({"type": "say_chunk", "id": "l2", "text": "Fresh"})
    assert client(1, "talks[0].chunks") == ["Fresh"] and client(0, "talks.length") == 1
    print("2 seamless swap: ok")

    received.clear()
    cmd({"type": "prepare_handover", "mic": False}, 300)
    assert client(2, "videoId") == "avA"
    pg.evaluate("window.__clients[1].emit('CONNECTION_CLOSED', 'CONNECTION_CLOSED_CODE_SERVER_CLOSED_CONNECTION', 'max duration')")
    pg.wait_for_timeout(200)
    assert types() == ["handover_ready", "session_started"], types()
    assert vis("avA") and not vis("avB")
    print("3 rescue when the old session dies before the swap: ok")

    received.clear()
    token_fail["on"] = True
    cmd({"type": "prepare_handover", "mic": False}, 400)
    assert types() == ["handover_failed"] and "429" in received[0]["reason"], received
    assert vis("avA")
    print("4 plan refuses a second session -> handover_failed: ok")

    received.clear()
    token_fail["on"] = False
    cmd({"type": "prepare_handover", "mic": False}, 300)
    cmd({"type": "cancel_handover"}, 200)
    n = pg.evaluate("window.__clients.length")
    assert pg.evaluate(f"window.__clients[{n-1}].stopped") is True and vis("avA")
    print("5 cancel throws the warm session away: ok")

    received.clear()
    pg.evaluate("window.__clients[2].emit('CONNECTION_CLOSED', 'CONNECTION_CLOSED_CODE_SERVER_CLOSED_CONNECTION', 'max duration')")
    pg.wait_for_timeout(200)
    assert types() == ["session_ended"], types()
    assert not vis("avA") and not vis("avB")
    print("6 session ends with nothing warm -> session_ended: ok")

    received.clear()
    cmd({"type": "start_session", "mic": True}, 400)
    n = pg.evaluate("window.__clients.length")
    assert types() == ["session_started"] and pg.evaluate(f"window.__clients[{n-1}].opts.disableInputAudio") is None
    print("7 restart with mic: ok")
    b.close()
print("page errors:", errors)
