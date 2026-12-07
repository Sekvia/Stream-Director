// Stream Director overlay: runs inside an OBS Browser Source.
// Talks to the Stream Director app over a local WebSocket and drives the Anam avatar.
//
// Two video "slots" (A and B) allow a seamless handover: before a session hits its time limit,
// the next session starts hidden in the spare slot, and at a pause between sentences the overlay
// cross-fades to it and closes the old one.
(() => {
  "use strict";
  const params = new URLSearchParams(location.search);
  const KEY = params.get("k") || "";
  const LOOK = params.get("look") || "bubble"; // bubble | rounded | cutout | raw
  const DEBUG = params.get("debug") === "1";
  const { createClient, AnamEvent } = window.anam;

  document.body.classList.add(LOOK, ...(DEBUG ? ["debug"] : []));
  const canvas = document.getElementById("key");
  const debugEl = document.getElementById("debug");

  const slots = {
    A: { video: document.getElementById("avA"), client: null },
    B: { video: document.getElementById("avB"), client: null },
  };
  let activeKey = "A";
  let pending = null; // { key, client, ready } while a handover session warms up
  let ws = null;
  let starting = false;
  let wantedMic = null; // null = no session wanted
  const streams = new Map(); // line id -> { stream, chain }
  const readyClients = new WeakSet(); // clients whose session is live (can speak)
  let currentLineId = null;
  const seenUserMessages = new Set();

  const active = () => slots[activeKey];
  const spareKey = () => (activeKey === "A" ? "B" : "A");

  function debug(msg) {
    if (!DEBUG) return;
    debugEl.textContent = `[${new Date().toLocaleTimeString()}] ${msg}\n` + debugEl.textContent.slice(0, 600);
  }

  function send(obj) {
    if (ws && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify(obj));
  }

  function errText(e) {
    return String((e && e.message) || e);
  }

  // ---------------------------------------------------------------- WebSocket to the app
  function connect() {
    const proto = location.protocol === "https:" ? "wss" : "ws";
    ws = new WebSocket(`${proto}://${location.host}/ws?k=${encodeURIComponent(KEY)}`);
    ws.binaryType = "arraybuffer";
    ws.onopen = () => { debug("connected to Stream Director"); send({ type: "hello" }); };
    ws.onmessage = (ev) => {
      if (ev.data instanceof ArrayBuffer) { micFeed(ev.data); return; } // co-host mic sound
      let cmd;
      try { cmd = JSON.parse(ev.data); } catch { return; }
      handle(cmd).catch((e) => { debug("error: " + e); send({ type: "error", text: errText(e) }); });
    };
    ws.onclose = () => { debug("app disconnected, retrying"); setTimeout(connect, 2000); };
  }

  async function handle(cmd) {
    switch (cmd.type) {
      case "start_session": wantedMic = !!cmd.mic; return startSession();
      case "stop_session": wantedMic = null; return stopSession();
      case "say_start": return sayStart(cmd.id);
      case "say_chunk": return sayChunk(cmd.id, cmd.text);
      case "say_end": return sayEnd(cmd.id);
      case "interrupt": return interrupt();
      case "prepare_handover": return prepareHandover(!!cmd.mic);
      case "commit_handover": return commitHandover();
      case "cancel_handover": return cancelHandover();
    }
  }

  // ---------------------------------------------------------------- Avatar sessions
  async function fetchToken() {
    const r = await fetch(`/api/session-token?k=${encodeURIComponent(KEY)}&look=${encodeURIComponent(LOOK)}`);
    const body = await r.json().catch(() => ({}));
    if (!r.ok || !body.sessionToken) throw new Error(body.error || `session token failed (${r.status})`);
    return body.sessionToken;
  }

  // ---------------------------------------------------------------- Co-host mic
  // The app records the microphone itself (shared with OBS) and sends it here as 16 kHz mono 16-bit
  // PCM. We turn it into a MediaStream and give that to Anam, so this page never asks OBS's browser
  // for a microphone (which would need OBS started with --enable-media-stream).
  const MIC_RATE = 16000;
  const MIC_MAX_BUFFER = MIC_RATE * 0.3; // drop older sound beyond 300 ms so the host never lags behind
  let micPipe = null; // { ctx, dest, push(Float32Array) }
  let micChunks = 0;

  const WORKLET = `class SdMic extends AudioWorkletProcessor {
    constructor() { super(); this.q = []; this.off = 0; this.n = 0;
      this.port.onmessage = (e) => { this.q.push(e.data); this.n += e.data.length;
        while (this.n - this.off > ${MIC_MAX_BUFFER} && this.q.length > 1) { this.n -= this.q[0].length; this.q.shift(); this.off = 0; } }; }
    process(inputs, outputs) { const out = outputs[0][0]; let i = 0;
      while (i < out.length && this.q.length) { const b = this.q[0]; const take = Math.min(out.length - i, b.length - this.off);
        out.set(b.subarray(this.off, this.off + take), i); i += take; this.off += take;
        if (this.off >= b.length) { this.n -= b.length; this.q.shift(); this.off = 0; } }
      if (i < out.length) out.fill(0, i);
      return true; } }
    registerProcessor("sd-mic", SdMic);`;

  async function micSetup() {
    if (micPipe) return micPipe;
    const ctx = new AudioContext({ sampleRate: MIC_RATE });
    const dest = ctx.createMediaStreamDestination();
    let push;
    if (ctx.audioWorklet) {
      const url = URL.createObjectURL(new Blob([WORKLET], { type: "text/javascript" }));
      await ctx.audioWorklet.addModule(url);
      URL.revokeObjectURL(url);
      const node = new AudioWorkletNode(ctx, "sd-mic", { numberOfInputs: 0, outputChannelCount: [1] });
      node.connect(dest);
      push = (f) => node.port.postMessage(f, [f.buffer]);
    } else {
      // Older browsers: a ScriptProcessor does the same job.
      const q = [];
      let n = 0;
      const node = ctx.createScriptProcessor(1024, 1, 1);
      node.onaudioprocess = (e) => {
        const out = e.outputBuffer.getChannelData(0);
        let i = 0;
        while (i < out.length && q.length) {
          const b = q[0], take = Math.min(out.length - i, b.length);
          out.set(b.subarray(0, take), i); i += take; n -= take;
          if (take === b.length) q.shift(); else q[0] = b.subarray(take);
        }
        if (i < out.length) out.fill(0, i);
      };
      node.connect(dest);
      push = (f) => { q.push(f); n += f.length; while (n > MIC_MAX_BUFFER && q.length > 1) n -= q.shift().length; };
    }
    if (ctx.state !== "running") { try { await ctx.resume(); } catch {} }
    if (ctx.state !== "running") send({ type: "error", text: "co-host mic: the overlay's audio is paused by the browser, so the host can't hear you" });
    micPipe = { ctx, dest, push };
    debug("co-host mic ready");
    return micPipe;
  }

  function micFeed(buf) {
    if (!micPipe) return;
    const pcm = new Int16Array(buf);
    const f = new Float32Array(pcm.length);
    for (let i = 0; i < pcm.length; i++) f[i] = pcm[i] / 32768;
    micPipe.push(f);
    if (++micChunks % 250 === 0) debug(`mic: ${micChunks} chunks received`);
  }

  /** A separate copy of the mic stream for each avatar session (closing one doesn't cut the other). */
  async function micStreamForSession() {
    const m = await micSetup();
    return m.dest.stream.clone();
  }

  /** Creates a client for a slot. Events only count while the client is the active (or pending) one. */
  function makeClient(token, mic, slotKey) {
    const c = createClient(token, mic ? {} : { disableInputAudio: true });
    const slot = slots[slotKey];
    const isActive = () => active().client === c;
    const isPending = () => !!pending && pending.client === c;
    let sessionReady = false;
    let videoPlaying = false;
    const checkPendingReady = () => {
      if (sessionReady && videoPlaying && isPending() && !pending.ready) {
        pending.ready = true;
        debug("next session ready");
        send({ type: "handover_ready" });
      }
    };

    c.addListener(AnamEvent.SESSION_READY, () => {
      sessionReady = true;
      readyClients.add(c);
      if (isActive()) { debug("avatar live"); send({ type: "session_started" }); }
      checkPendingReady();
    });
    c.addListener(AnamEvent.VIDEO_PLAY_STARTED, () => {
      videoPlaying = true;
      if (isActive()) show(slot);
      checkPendingReady();
    });
    c.addListener(AnamEvent.CONNECTION_CLOSED, (reason, details) => {
      const why = details ? `${reason}: ${details}` : String(reason);
      if (isActive()) {
        slot.client = null;
        // If the next session is already warm, swap to it right away instead of going blank.
        if (pending && pending.ready) { debug("session ended, promoting the warm one"); promote(); return; }
        hideAll();
        debug("session closed: " + why);
        send({ type: "session_ended", reason: why });
      } else if (isPending()) {
        slots[pending.key].client = null;
        pending = null;
        send({ type: "handover_failed", reason: why });
      }
    });
    c.addListener(AnamEvent.MESSAGE_STREAM_EVENT_RECEIVED, (e) => {
      if (isActive() && e.role === "persona" && e.endOfSpeech) send({ type: "speech_done", id: currentLineId });
    });
    c.addListener(AnamEvent.TALK_STREAM_INTERRUPTED, (id) => {
      if (!isActive()) return;
      streams.delete(id);
      send({ type: "speech_done", id });
    });
    c.addListener(AnamEvent.MESSAGE_DELIVERY_FAILED, (f) => {
      if (!isActive()) return;
      send({ type: "error", text: "avatar did not confirm a line" });
      send({ type: "speech_done", id: f && f.correlationId });
    });
    c.addListener(AnamEvent.MESSAGE_HISTORY_UPDATED, (messages) => {
      if (!isActive()) return;
      const last = messages[messages.length - 1];
      if (last && last.role === "user" && !seenUserMessages.has(last.id) && last.content) {
        seenUserMessages.add(last.id);
        send({ type: "host_said", text: last.content });
      }
    });
    c.addListener(AnamEvent.SERVER_WARNING, (m) => debug("anam warning: " + m));
    return c;
  }

  /** Starts (or restarts) the avatar in the active slot. */
  async function startSession() {
    if (starting) return;
    starting = true;
    try {
      await cancelHandover();
      const slot = active();
      const old = slot.client;
      slot.client = null;
      streams.clear();
      hideAll();
      if (old) { try { await old.stopStreaming(); } catch {} }

      const token = await fetchToken();
      const input = wantedMic ? await micStreamForSession() : undefined;
      const c = makeClient(token, wantedMic, activeKey);
      slot.client = c;
      slot.video.muted = false;
      await c.streamToVideoElement(slot.video.id, input);
      if (LOOK === "cutout") startKeying();
    } catch (e) {
      debug("start failed: " + e);
      active().client = null;
      send({ type: "error", text: errText(e) });
      send({ type: "session_ended", reason: "start failed" });
    } finally {
      starting = false;
    }
  }

  async function stopSession() {
    await cancelHandover();
    const slot = active();
    const c = slot.client;
    slot.client = null;
    streams.clear();
    hideAll();
    if (c) {
      try { await c.stopStreaming(); } catch {}
      send({ type: "session_ended", reason: "stopped" });
    }
  }

  /** Starts the next session hidden in the spare slot. */
  async function prepareHandover(mic) {
    if (pending || !active().client) return;
    const key = spareKey();
    const slot = slots[key];
    pending = { key, client: null, ready: false };
    try {
      const token = await fetchToken();
      if (!pending || pending.key !== key) return; // cancelled meanwhile
      const input = mic ? await micStreamForSession() : undefined;
      if (!pending || pending.key !== key) return;
      const c = makeClient(token, mic, key);
      pending.client = c;
      slot.client = c;
      slot.video.classList.add("hidden");
      slot.video.muted = true;
      await c.streamToVideoElement(slot.video.id, input);
      debug("next session starting in the background");
    } catch (e) {
      if (pending && pending.key === key) {
        slot.client = null;
        pending = null;
        send({ type: "handover_failed", reason: errText(e) });
      }
    }
  }

  function commitHandover() {
    if (pending && pending.ready) promote();
  }

  /** Makes the warm session the live one and closes the old one. */
  function promote() {
    const old = active();
    const oldClient = old.client;
    activeKey = pending.key;
    pending = null;
    const now = active();
    old.client = null; // from here on the old client's events are ignored
    streams.clear();
    now.video.muted = false;
    now.video.classList.remove("hidden");
    old.video.classList.add("hidden");
    debug("switched to the fresh session");
    send({ type: "session_started" });
    if (oldClient) setTimeout(() => { oldClient.stopStreaming().catch(() => {}); }, 700);
  }

  async function cancelHandover() {
    if (!pending) return;
    const p = pending;
    pending = null;
    const slot = slots[p.key];
    slot.client = null;
    slot.video.classList.add("hidden");
    if (p.client) { try { await p.client.stopStreaming(); } catch {} }
  }

  function show(slot) {
    slot.video.classList.remove("hidden");
    canvas.classList.remove("hidden");
  }

  function hideAll() {
    slots.A.video.classList.add("hidden");
    slots.B.video.classList.add("hidden");
    canvas.classList.add("hidden");
  }

  // ---------------------------------------------------------------- Speaking
  function sayStart(id) {
    const client = active().client;
    // Not live yet (still starting): skip the line instead of erroring.
    if (!client || !readyClients.has(client)) { debug("skipped a line: avatar not live yet"); send({ type: "speech_done", id }); return; }
    currentLineId = id;
    let stream;
    try {
      stream = client.createTalkMessageStream(id);
    } catch (e) {
      debug("could not start line: " + e);
      send({ type: "speech_done", id });
      return;
    }
    streams.set(id, { stream, chain: Promise.resolve() });
  }

  function sayChunk(id, text) {
    const s = streams.get(id);
    if (!s || !text) return;
    // Keep chunks in order.
    s.chain = s.chain.then(async () => {
      if (s.stream.isActive()) await s.stream.streamMessageChunk(text, false);
    }).catch((e) => debug("chunk failed: " + e));
  }

  function sayEnd(id) {
    const s = streams.get(id);
    if (!s) return;
    s.chain = s.chain.then(async () => {
      if (s.stream.isActive()) await s.stream.endMessage();
    }).catch((e) => debug("end failed: " + e)).finally(() => streams.delete(id));
  }

  function interrupt() {
    streams.clear();
    const client = active().client;
    if (client) { try { client.interruptPersona(); } catch {} }
    if (currentLineId) send({ type: "speech_done", id: currentLineId });
  }

  // ---------------------------------------------------------------- Green-screen keying (cut-out look)
  let keying = false;
  function startKeying() {
    if (keying) return;
    const gl = canvas.getContext("webgl", { premultipliedAlpha: false, alpha: true });
    if (!gl) { debug("WebGL not available, showing video instead"); document.body.classList.replace("cutout", "raw"); return; }
    keying = true;
    const vs = `attribute vec2 p; varying vec2 uv;
      void main(){ uv = vec2((p.x+1.0)/2.0, 1.0-(p.y+1.0)/2.0); gl_Position = vec4(p,0.0,1.0); }`;
    // Distance from the key colour in chroma (Cb/Cr) space, with a soft edge and spill reduction.
    const fs = `precision mediump float; varying vec2 uv; uniform sampler2D tex;
      uniform vec3 keyColor; uniform float similarity; uniform float smoothness; uniform float spill;
      vec2 chroma(vec3 c){ return vec2(-0.169*c.r-0.331*c.g+0.5*c.b, 0.5*c.r-0.419*c.g-0.081*c.b); }
      void main(){
        vec4 c = texture2D(tex, uv);
        float d = distance(chroma(c.rgb), chroma(keyColor));
        float a = smoothstep(similarity, similarity + smoothness, d);
        float s = pow(clamp((d - similarity) / spill, 0.0, 1.0), 1.5);
        float lum = dot(c.rgb, vec3(0.2126, 0.7152, 0.0722));
        vec3 rgb = mix(vec3(lum), c.rgb, s);
        gl_FragColor = vec4(rgb * a, a);
      }`;
    function shader(type, src) { const s = gl.createShader(type); gl.shaderSource(s, src); gl.compileShader(s); return s; }
    const prog = gl.createProgram();
    gl.attachShader(prog, shader(gl.VERTEX_SHADER, vs));
    gl.attachShader(prog, shader(gl.FRAGMENT_SHADER, fs));
    gl.linkProgram(prog);
    gl.useProgram(prog);
    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1,-1, 1,-1, -1,1, 1,1]), gl.STATIC_DRAW);
    const loc = gl.getAttribLocation(prog, "p");
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    const key = (params.get("key") || "00ff00").replace("#", "");
    gl.uniform3f(gl.getUniformLocation(prog, "keyColor"),
      parseInt(key.slice(0, 2), 16) / 255, parseInt(key.slice(2, 4), 16) / 255, parseInt(key.slice(4, 6), 16) / 255);
    gl.uniform1f(gl.getUniformLocation(prog, "similarity"), parseFloat(params.get("similarity") || "0.12"));
    gl.uniform1f(gl.getUniformLocation(prog, "smoothness"), parseFloat(params.get("smoothness") || "0.08"));
    gl.uniform1f(gl.getUniformLocation(prog, "spill"), parseFloat(params.get("spill") || "0.1"));
    gl.clearColor(0, 0, 0, 0);

    function draw() {
      const video = active().video; // follows the live session across handovers
      if (video.videoWidth && active().client) {
        if (canvas.width !== video.videoWidth) { canvas.width = video.videoWidth; canvas.height = video.videoHeight; }
        gl.viewport(0, 0, canvas.width, canvas.height);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, video);
        gl.clear(gl.COLOR_BUFFER_BIT);
        gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      }
      requestAnimationFrame(draw);
    }
    requestAnimationFrame(draw);
  }

  connect();
})();
