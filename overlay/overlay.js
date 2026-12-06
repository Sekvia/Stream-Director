// Stream Director overlay: runs inside an OBS Browser Source.
// Talks to the Stream Director app over a local WebSocket and drives the Anam avatar.
(() => {
  "use strict";
  const params = new URLSearchParams(location.search);
  const KEY = params.get("k") || "";
  const LOOK = params.get("look") || "bubble"; // bubble | rounded | cutout | raw
  const DEBUG = params.get("debug") === "1";
  const { createClient, AnamEvent } = window.anam;

  document.body.classList.add(LOOK, ...(DEBUG ? ["debug"] : []));
  const video = document.getElementById("av");
  const canvas = document.getElementById("key");
  const debugEl = document.getElementById("debug");

  let ws = null;
  let client = null;
  let starting = false;
  let wantedMic = null; // null = no session wanted
  const streams = new Map(); // line id -> { stream, chain }
  let currentLineId = null;
  const seenUserMessages = new Set();

  function debug(msg) {
    if (!DEBUG) return;
    debugEl.textContent = `[${new Date().toLocaleTimeString()}] ${msg}\n` + debugEl.textContent.slice(0, 600);
  }

  function send(obj) {
    if (ws && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify(obj));
  }

  // ---------------------------------------------------------------- WebSocket to the app
  function connect() {
    const proto = location.protocol === "https:" ? "wss" : "ws";
    ws = new WebSocket(`${proto}://${location.host}/ws?k=${encodeURIComponent(KEY)}`);
    ws.onopen = () => { debug("connected to Stream Director"); send({ type: "hello" }); };
    ws.onmessage = (ev) => {
      let cmd;
      try { cmd = JSON.parse(ev.data); } catch { return; }
      handle(cmd).catch((e) => { debug("error: " + e); send({ type: "error", text: String(e && e.message || e) }); });
    };
    ws.onclose = () => { debug("app disconnected, retrying"); setTimeout(connect, 2000); };
  }

  async function handle(cmd) {
    switch (cmd.type) {
      case "start_session": wantedMic = !!cmd.mic; return startSession();
      case "stop_session": wantedMic = null; return stopSession("stopped");
      case "say_start": return sayStart(cmd.id);
      case "say_chunk": return sayChunk(cmd.id, cmd.text);
      case "say_end": return sayEnd(cmd.id);
      case "interrupt": return interrupt();
    }
  }

  // ---------------------------------------------------------------- Avatar session
  async function startSession() {
    if (starting) return;
    starting = true;
    try {
      if (client) await stopSession("restart", true);
      const r = await fetch(`/api/session-token?k=${encodeURIComponent(KEY)}&look=${encodeURIComponent(LOOK)}`);
      const body = await r.json().catch(() => ({}));
      if (!r.ok || !body.sessionToken) throw new Error(body.error || `session token failed (${r.status})`);

      const options = wantedMic ? {} : { disableInputAudio: true };
      const c = createClient(body.sessionToken, options);
      client = c;
      c.addListener(AnamEvent.SESSION_READY, () => { debug("avatar live"); send({ type: "session_started" }); });
      c.addListener(AnamEvent.VIDEO_PLAY_STARTED, () => { video.classList.remove("hidden"); canvas.classList.remove("hidden"); });
      c.addListener(AnamEvent.CONNECTION_CLOSED, (reason, details) => {
        if (client !== c) return; // an old session closing
        client = null;
        hide();
        debug("session closed: " + reason);
        send({ type: "session_ended", reason: details ? `${reason}: ${details}` : String(reason) });
      });
      c.addListener(AnamEvent.MESSAGE_STREAM_EVENT_RECEIVED, (e) => {
        if (e.role === "persona" && e.endOfSpeech) send({ type: "speech_done", id: currentLineId });
      });
      c.addListener(AnamEvent.TALK_STREAM_INTERRUPTED, (id) => {
        streams.delete(id);
        send({ type: "speech_done", id });
      });
      c.addListener(AnamEvent.MESSAGE_DELIVERY_FAILED, (f) => {
        send({ type: "error", text: "avatar did not confirm a line" });
        send({ type: "speech_done", id: f && f.correlationId });
      });
      c.addListener(AnamEvent.MESSAGE_HISTORY_UPDATED, (messages) => {
        const last = messages[messages.length - 1];
        if (last && last.role === "user" && !seenUserMessages.has(last.id) && last.content) {
          seenUserMessages.add(last.id);
          send({ type: "host_said", text: last.content });
        }
      });
      c.addListener(AnamEvent.SERVER_WARNING, (m) => debug("anam warning: " + m));

      await c.streamToVideoElement("av");
      if (LOOK === "cutout") startKeying();
    } catch (e) {
      debug("start failed: " + e);
      send({ type: "error", text: String(e && e.message || e) });
      send({ type: "session_ended", reason: "start failed" });
    } finally {
      starting = false;
    }
  }

  async function stopSession(why, quiet) {
    const c = client;
    client = null;
    streams.clear();
    hide();
    if (c) {
      try { await c.stopStreaming(); } catch {}
      if (!quiet) send({ type: "session_ended", reason: why });
    }
  }

  function hide() {
    video.classList.add("hidden");
    canvas.classList.add("hidden");
  }

  // ---------------------------------------------------------------- Speaking
  function sayStart(id) {
    if (!client) { send({ type: "speech_done", id }); return; }
    currentLineId = id;
    const stream = client.createTalkMessageStream(id);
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
      if (video.videoWidth) {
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
