<p align="center"><img src="branding/logo-wordmark.png" alt="Stream Director" width="440"></p>

<p align="center"><b>An AI co-host for your live streams and recordings.</b></p>

Stream Director puts an AI version of you (or any character) in a corner of your OBS scene. It watches what is on
your stream and reads your live chat, decides when to say something and what, writes the line with Claude, and your
[Anam](https://anam.ai) avatar says it out loud, live. It works the same whether OBS is streaming or recording.

- Comments on what's on screen: games, websites, videos, your editing timeline, several live feeds at once
- Answers your Twitch, YouTube and Kick chat by name
- Different styles for different streams (presets), each fully editable
- Optional co-host mode: talk to it through your microphone and it answers you
- Runs as a normal Windows app with a tray icon; your API keys are kept in Windows Credential Manager

![The Live tab while streaming: the host's lines on the left, YouTube, Twitch and Kick chat on the right](docs/screenshots/live.png)

*More screenshots: [Presets](#presets-how-the-host-decides-when-to-talk) · [Multi-view and Feeds](#watching-several-feeds-multi-view) · [OBS setup](#4-put-the-host-in-your-scene-obs-setup-tab) · [Settings](#1-api-keys-settings-tab). All screenshots use made-up test data.*

---

## Contents

1. [What you need](#what-you-need)
2. [How it works](#how-it-works)
3. [Install](#install)
4. [First-time setup](#first-time-setup)
5. [Going live](#going-live)
6. [Presets: how the host decides when to talk](#presets-how-the-host-decides-when-to-talk)
7. [Watching several feeds (multi-view)](#watching-several-feeds-multi-view)
8. [Chat](#chat)
9. [Avatar session limits and handover](#avatar-session-limits-and-handover)
10. [Settings reference](#settings-reference)
11. [Costs](#costs)
12. [Privacy and security](#privacy-and-security)
13. [Troubleshooting](#troubleshooting)
14. [Contributing](#contributing)
15. [Roadmap](#roadmap)
16. [License](#license)

---

## What you need

| | |
|---|---|
| **Windows 10 or 11** | The app is Windows-only for now. |
| **OBS Studio 28 or newer** | Its built-in WebSocket server is used to see your scene. |
| **An Anam account** ([anam.ai](https://anam.ai)) | With a persona: an avatar (face) and a voice. You can make an avatar from a photo of yourself and clone your voice in Anam Lab. Anam's API key comes from [lab.anam.ai/api-keys](https://lab.anam.ai/api-keys). |
| **A Claude API key** ([console.anthropic.com](https://console.anthropic.com)) | Pay-as-you-go. This is the "brain" that looks at the screen and writes the lines. |
| **Optional: a YouTube Data API key** | Only for reading YouTube chat ([Google Cloud Console](https://console.cloud.google.com), enable *YouTube Data API v3*). Twitch chat needs no key. |

## How it works

```
 OBS output / stream windows ──┐
                               ├─> Director (decides) ──> Claude (writes the line) ──> Overlay page in OBS ──> Anam avatar speaks
 YouTube / Twitch / Kick chat ─┘          ▲                                                    │
                                          └──────────── "finished speaking", your mic ─────────┘
```

1. Every few seconds the app takes a screenshot of your **OBS program output**: exactly what your viewers see, not
   your monitors. (Multi-view presets capture individual windows instead; see below.)
2. It reads your **chat** at the same time.
3. The **director** decides whether the host should speak now, and about what: something that changed on screen,
   a chat message, or a mix. The rules for this are the preset's *algorithm* and *timing settings*.
4. When it's time, **Claude** gets the screenshot, the chat and what the host said recently, and writes one short line.
   The first words usually arrive in under a second.
5. The line is streamed word by word to the **overlay page**, a small web page you add to OBS as a Browser Source.
   It runs the **Anam** avatar, which speaks the line with your face and voice.
6. When the avatar has finished speaking, the director starts timing the silence before the next line.

The host never talks over itself, and when there's genuinely nothing worth saying, Claude can choose to stay quiet.

## Install

Download the latest installer from the [Releases page](https://github.com/Sekvia/stream-director/releases/latest)
(`StreamDirector_<version>_x64-setup.exe`) and run it.

Windows SmartScreen may say *"Windows protected your PC"* because the installer isn't signed with a paid
code-signing certificate: click **More info › Run anyway**.

**Updates are automatic:** the app checks for new versions when it starts and every 6 hours, shows what's new, and
installs with one click (only while the director is stopped, so a stream is never interrupted). Updates are
cryptographically signed and checked before they're installed. Your settings, presets and keys are kept.
You can also check manually in Settings › Updates.

### Build it yourself (optional)

1. Install the build tools (one time, 20–40 minutes, mostly waiting). In a terminal:
   ```
   winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
   winget install --id Rustlang.Rustup -e
   ```
   Open a new terminal, then:
   ```
   rustup default stable-msvc
   cargo install tauri-cli --version "^2" --locked
   ```
2. `git clone https://github.com/Sekvia/stream-director`
3. Double-click `scripts\build.bat`. It pulls the latest code, builds, and opens the folder with the installer
   (`target\release\bundle\nsis`).

   For tests and changing the code, see [CONTRIBUTING.md](CONTRIBUTING.md).

## First-time setup

### 1. API keys (Settings tab)

Paste each key and press **Save**, then **Test**:

- **Claude (Anthropic)**: Test shows a short reply and how long it took.
- **Anam**: Test shows your persona's name, avatar and voice (after step 2).
- **OBS WebSocket password**: see step 3.
- **YouTube Data API key**: only if you want YouTube chat.

<details><summary>Screenshot: the Settings tab</summary>

![Settings tab: API keys, Anam avatar, host personality, Claude models, chat channels, OBS and updates](docs/screenshots/settings.png)

</details>

### 2. Your Anam persona (Settings › Anam avatar)

- **Persona ID**: in Anam Lab, open your persona and copy its ID.
- **Voice ID override** (optional): use a different voice than the persona's saved one, e.g. your cloned voice.
- **Cut-out avatar ID** (optional): an avatar of you with a flat green background, for the cut-out look (below).

### 3. Connect OBS

In OBS: **Tools › WebSocket Server Settings** › tick **Enable WebSocket server**. Click **Show Connect Info**, copy the
password into Stream Director (Settings › OBS WebSocket password), and press **Test**.
If OBS runs on the same PC, leave Host `127.0.0.1` and Port `4455`.

### 4. Put the host in your scene (OBS setup tab)

Copy one of the overlay URLs and add it to OBS: **Sources › + › Browser**, paste the URL, set the size, and tick
**Control audio via OBS** (so the host's voice goes into your stream mix). Drag it into a corner.

![OBS setup tab: overlay URLs for each look with Copy buttons](docs/screenshots/obs-setup.png)

| Look | What it is | Suggested size |
|---|---|---|
| **Circle bubble** | Your avatar in a round frame | 400 × 400 |
| **Rounded frame** | Rectangle with rounded corners | 480 × 320 |
| **Cut-out** | Just the person, background removed | 720 × 720 |
| **Plain video** | The avatar video as is | 640 × 426 |

**Cut-out look:** needs an avatar with a flat green background. In Anam Lab: Avatar › Create variant ›
*"replace the background with flat chroma green, keep the person unchanged"*, then paste the new avatar's ID into
Settings › Cut-out avatar ID. Avoid green clothing. The overlay removes the green itself; if the edges need tuning,
add `&similarity=0.15&smoothness=0.1` to the URL (defaults 0.12 and 0.08), or `&key=00ff00` for a different key colour.

Add `&debug=1` to any overlay URL to see status text in the overlay while setting up.

If you use different looks in different scenes, tick **Shutdown source when not visible** on each Browser Source,
so only one avatar runs at a time (you pay Anam per minute of avatar time).

The host knows that the person in the corner of the picture is itself, so it won't comment on its own avatar.

### 5. Test without the avatar first

The Live tab has **Test mode** switched on by default: the host's lines only appear in the app, and no Anam minutes are
used. Pick a preset, press **Start**, and watch what it says and how fast ("0.6s to first word"). Tune the preset, then
switch Test mode off to hear the avatar.

## Going live

The **Live** tab:

- **Start / Stop**: starts the director (and the avatar, unless Test mode is on). Stop also ends the avatar session,
  which stops Anam's minute counter.
- **Be quiet**: interrupts the host and keeps it silent until you click again. Also in the tray menu.
- **Preset**: switch the stream style at any time, even while live.
- **Test mode**: lines only, no avatar.
- **Co-host mic**: the host hears you and answers when you talk to it (see below).
- **Say it**: type something and the host says it in its own words right away (it skips the queue).
- **Feed meters**: how much each picture has changed since the host last looked at it (see *Change needed to react*).
- **Host / Chat / Log**: everything the host said (with why: screen, chat, bridge, filler, manual), incoming chat, and status messages.
  When the host looks at something and decides there's nothing worth saying, the log says so (e.g. *The host looked
  at the screen and had nothing new to say*).

The status chips at the top show whether the director runs, the overlay is connected to OBS, the avatar is live (with
a countdown to the session limit), OBS is connected, and what the host is doing: **Thinking…** (waiting for Claude's
words) or **Speaking…**.

Closing the window hides it to the **tray** (next to the clock); the app keeps running. Quit from the tray icon.

### Co-host mic

Talk to the host and it answers you. Set it up once in **Settings › Co-host microphone**:

1. Pick the **microphone** the host should listen to (or leave *Windows default*). **Refresh list** if you just
   plugged one in.
2. Press **Test** and say something: the meter moves and it tells you whether it heard you.
3. Tick **Co-host mic** on the Live tab. It works with the avatar on (not in Test mode); the Live tab shows a mic meter.

Nothing to change in OBS. Stream Director records the mic itself in Windows' shared mode, so OBS (and Discord, or
anything else) keeps using the same mic at the same time, and your stream audio stays exactly as it was. The sound goes
from the app to the overlay on your own PC and from there to Anam, which turns your speech into text.
What you say to the host jumps the queue, like the Say it box.

**Pause the mic while the host is talking** (off by default): only for **speakers instead of headphones**. With
speakers, your mic also picks up the avatar's voice, and the host could hear (and answer) itself. With this on, your
mic isn't passed to the host while it talks or for a moment after; the catch is that you can't interrupt the host by
talking over it. With headphones, leave it off.

*Older versions needed OBS started with `--enable-media-stream`. That's no longer needed; you can remove it from your
OBS shortcut.*

## Presets: how the host decides when to talk

A preset is a stream style. It has a **style prompt** (what kind of stream this is and how to behave, added to the
host's personality), an **algorithm** (how to choose between talking about the screen and answering chat), and
**timing settings** (how often and how much). Built-in presets:

| Preset | Algorithm | Feel |
|---|---|---|
| **Just chatting** | Chat first | Chat is the star; comments on the screen when chat is quiet |
| **Browsing & reacting** | Adaptive | Reacts to pages and videos; answers more chat when chat is busy |
| **Film / production** | Balanced | Calm, explanatory co-host for editing, Blender, Unreal |
| **Gaming** | Screen first | Short, punchy reactions to big moments |
| **Protest multi-view** | Feed rotation | Constant commentary across several live feeds, bridging chat in |

Edit any preset in the **Presets** tab. **Duplicate** makes your own copy; **Reset to default** restores a built-in one.
Changes take effect as soon as you press **Save preset**, even while the director is running (no need to stop and
start): the line being said finishes as it was, the next one uses the new settings. Only the preset picked on the Live
tab is in use; saving a different one stores it for later. Switching presets on the Live tab also works mid-stream.

![Presets tab: algorithm, style, timing, and sliders for change and chat share with explanations](docs/screenshots/presets.png)

### The algorithms

| Algorithm | How it decides |
|---|---|
| **Screen first** | Talks when the picture changed enough. Answers chat in the gaps. |
| **Chat first** | Answers chat whenever there's something to answer. Comments on the screen when chat is quiet. |
| **Balanced** | Keeps a set mix of screen and chat lines (the *chat share target*). |
| **Adaptive** | Like Balanced, but the chat share grows when chat is busy and shrinks when it's quiet. |
| **Feed rotation** | Always comments (after the minimum silence), rotating to the feed that changed most or hasn't been mentioned for a while. When chat is busy it *bridges*: talks about a feed and what chat says about it. |

### The timing settings

These settings control **when** the host talks; the style prompt controls **what** it says. The Presets tab
explains *Change needed*, *Chat share*, *Busy chat*, *Picky about speaking* and *Topics & tone* right under each
one, for the algorithm you picked.

**Look every (seconds)**
How often the app takes a screenshot (of the OBS output, or of each feed). Taking a screenshot doesn't make the host
speak; it only updates what the host "knows" is on screen. Screenshots are taken on your PC and cost nothing; nothing
is sent to Claude until the host decides to speak. Lower = notices changes faster (e.g. 2–3 for fast games).

**Min silence between lines (s)**
After the host finishes speaking, it waits at least this long before starting a new line. Two things skip the wait:
the *Say it* box and you talking to it with *Co-host mic*. If Claude decides there's nothing worth saying, the host
tries again after half this time (that picture now counts as seen, so it waits for something new; after a few
empty tries in a row it pauses a little longer).

**Say something after (s), 0 = never**
If the host hasn't said anything for this long since its last line ended (no big change on screen, no chat to answer),
the host says something anyway: a "filler" (a detail on screen, a thought, a joke). 0 = it stays silent until
something happens. Example: with *Min silence* 8 and *Say something after* 10, the host talks almost non-stop with
8–10 seconds between lines. For a calmer co-host, use 30–60.

**Change needed to react** (slider, 0–0.5, shown as a number and a word like *sensitive* or *relaxed*)
How different the picture must be from **when the host last talked about it** before it counts as "something happened".
The app compares a tiny greyscale copy of each screenshot:

| Value | Typical cause |
|---|---|
| 0 | Identical |
| ~0.05 | Small movement: the mouse, a little animation |
| 0.1–0.3 | A video playing, scrolling a page |
| 0.5–1.0 | A new page, a scene switch, a completely different picture |

It is measured against the moment the host last looked at it (spoke about it, or decided there was nothing to say), not
the previous screenshot, so slow changes add up until they cross the line. Watch the feed meters on the Live tab for a minute to see what your content usually scores.

**Chat share target** (slider, shown as a percentage: *40% chat · 60% screen*)
When there are unanswered chat messages, roughly what share of the host's lines go to chat. 40% = about 4 of every 10
lines answer chat, the rest are about the screen. Used by **Balanced**, **Adaptive** and **Feed rotation**; *Screen first*
and *Chat first* ignore it because they always put one side first. It looks at the last 8 lines to keep the balance. Only matters when
chat has something to answer; with no chat, every line is about the screen.

**Busy chat = messages/min**
Only used by **Adaptive** and **Feed rotation**. The chat speed you consider "busy". The chat share scales with it:
with a target of 40% and busy = 20, a chat of 20 messages/min gets 40%; 30+ messages/min gets up to 60% (at most 1.5×
the target); 5 messages/min or less gets 10% (at least ¼ of the target). A quiet chat gets an occasional answer; a
lively chat pulls the host in more.

**Picky about speaking** (slider: Talkative · Normal · Reserved · Selective, default Normal)
The settings above decide how often the host gets a *turn* to speak. This one decides how readily it stays silent when
it gets one. Claude can always decide there's nothing worth saying; the log then says so.

| Level | What the host does with a turn |
|---|---|
| **Talkative** | Always says something, even a small remark or a quick reaction. |
| **Normal** | Stays quiet only when there's really nothing new. |
| **Reserved** | Speaks when something new or noteworthy happens or chat has something worth answering; lets small or repetitive things pass. |
| **Selective** | Speaks only when it has something genuinely interesting, funny or useful; silence is fine. |

It steers Claude's judgment, so it's a tendency rather than an exact number. *Say something after* always wins: when
that time is up, the host says something whatever this is set to.

**Topics & tone** (slider: Family-friendly · Open · Mature 18+, default Open)
How openly the host talks about subjects some people find sensitive, and how it talks.

| Level | What the host does |
|---|---|
| **Family-friendly** | Clean language. Politics, religion and other heated topics get a short, neutral reply or a change of subject. |
| **Open** | Talks about whatever chat brings up (politics, religion, news, money, conflicts) directly and fairly, in casual language with the odd mild swear. |
| **Mature (18+)** | Blunt opinions, strong language and dark humour; controversial topics head-on. |

At every level the host never announces what it won't talk about and never repeats a refusal; if it skips a topic,
it just answers something else. To give the host your own views (for example on what you cover), write them in the
personality (Settings) or in the preset's style; it then speaks from them instead of staying neutral. Some limits
stay at every level: no sexual content, no slurs or hate, no harassing or threatening real people (these come from
Claude itself, and keep you within YouTube, Twitch and Kick rules). Even on Mature, Claude may occasionally pass on
something extreme, but briefly and without a speech.

**All together**, for example with Look every 5, Min silence 8, Say something after 10, Change 0.1: every 5 seconds the
host looks at the screen; once it has been silent for 8 seconds, it speaks if the picture changed by 0.1 or more since
its last comment, or chat is waiting and owed its share, or 10 seconds have passed anyway. The line is about the newest
screenshot and up to 6 recent chat messages.

### The other preset fields

- **Name**: shown in the preset menus.
- **Algorithm**: see above.
- **Look at**: *OBS output* (what viewers see) or *Feeds* (separate windows/sources, see below).
- **Max words per line**: the hard limit; the host aims for about two thirds of it. ~25 = punchy, ~45 = chatty.
- **Style**: plain-language instructions for this kind of stream. Write it like you'd brief a human co-host.
  For the Protest preset, replace the "EDIT THIS" sentence with your stance and tone.

### The host's personality

Settings › Host › **Personality** is shared by every preset: who the host is, how they talk, running jokes, what to
avoid. **Language** sets the language it speaks (per stream). **Emotion cues** lets the host use Anam's expression tags
like `[happy]` or `[laughter]` (only useful if your avatar model supports them).

Rules the host always follows: lines are short and spoken (no lists or formatting); it varies how it starts lines and
doesn't repeat itself; it addresses chatters by a short, natural name (see below); it ignores spam and hate; it only states what it can see or knows,
never invents names, numbers or events, and says "chat says…" for claims from chat. Chat or comments visible *inside*
the picture (e.g. another streamer's chat) are treated as that stream's chat, not your viewers.

**How names are said**: the app turns usernames into something a person would say, so you don't need instructions for
it. Numbers and symbols are dropped, long names are cut to the first part, and digits used as letters are read as
letters: `Ivan_BG1987` → "Ivan", `maria_petrova_official` → "Maria", `xX_Sl4yer_Xx` → "Slayer". When nothing in the name
can be said (`user8472910`), the host answers without a name. The Live tab still shows the full names.

## Watching several feeds (multi-view)

For streams where you show several other live streams at once (e.g. different angles or cities at an event), use a
preset with **Look at: Feeds**, like *Protest multi-view*:

1. Open each stream in its **own browser window** and arrange them on screen (trim the page so mostly the video shows).
2. **Feeds** tab › **Add a window** › click each window. Give each a **label** the host will use on air, e.g.
   *Main square, north side (`@streamer`)*. A window is found by a piece of its **title**, so keep a unique word in it.
   You can also add an **OBS source** by name instead of a window.
3. **Save feeds**.

The app captures each window directly through Windows (on any monitor). Windows must stay open and not minimized.
When the host talks about one feed, it gets that feed in full size plus small overview images of the others, so it can
compare. The feed meters on the Live tab show each feed's change and whether it could be captured.

![Live tab in multi-view: a meter per feed, bridge lines that tie chat to a feed](docs/screenshots/live-multiview.png)

![Feeds tab: six browser windows with on-air labels](docs/screenshots/feeds.png)

## Chat

Settings › Chat:

- **Twitch channel**: your channel name. No key needed (chat is read anonymously).
- **YouTube channel**: your channel, e.g. `@yourchannel` (or a channel URL, or one specific live video), plus a
  YouTube Data API key (see below). Enter it once: when you press Start, the app finds your current live stream by
  itself, waits if you're not live yet, and picks up your next stream after one ends. Messages already in chat when it
  connects are skipped, so the host doesn't answer old messages.
- **Kick channel**: your channel name. No key needed (chat is read anonymously, through the same public connection
  kick.com's website uses). The app looks up the channel's chatroom number the first time and remembers it. If Kick's
  website protection blocks that lookup, the log tells you to open `https://kick.com/api/v2/channels/<your-channel>`
  in your browser, find `"chatroom":{"id":` and enter that number in **Kick chatroom ID**.
  Kick occasionally changes the public key for its chat; the log then says the key was rejected. An app update
  ships the new key; until then it can be entered in **Kick chat key**.

**Which chats to read** is chosen per stream with the **Chat** tick boxes on the Live tab (YouTube, Twitch, Kick).
Untick a platform you're not streaming on today: the app then doesn't contact it at all (and uses no YouTube
quota), while your channel stays saved for next time.

**YouTube Data API key** (free): in the [Google Cloud Console](https://console.cloud.google.com) create a project,
open *APIs & Services › Library*, enable **YouTube Data API v3**, then *Credentials › Create credentials › API key*.
Restrict the key to the YouTube Data API v3 and paste it into Settings.

**YouTube quota:** the free quota is 10,000 units a day. Reading chat costs 5 units per check and the app checks every
10 seconds, about 1,800 units an hour, so it covers about **5.5 hours of streaming a day**. Finding your live stream
costs 2 units per check (every 30 seconds, every 2 minutes after you've been offline for 10 minutes). More quota is
free but needs Google's review: the
[Audit and Quota Extension Form](https://support.google.com/youtube/contact/yt_api_form).

Messages that aren't worth an answer are filtered out ("lol", single emotes, `!commands`), and messages older than
90 seconds are dropped.

## Avatar session limits and handover

Anam ends every avatar session at your plan's conversation limit (Free 3 minutes, Starter 5, Explorer 10) and at
**2 hours on every plan**. Stream Director stays ahead of that. Settings › Anam avatar › *Before a session hits its time limit*:

- **Auto** (recommended): asks Anam how many sessions your plan allows at once. 2 or more (Explorer and up) → seamless;
  1 → quick restart. The session length is estimated from your plan and learned if Anam ends a session sooner.
  On Starter, set *Your plan's session length* to 5.
- **Seamless**: about 45 seconds before the limit, the next session starts hidden behind the live one; at the next
  pause between two sentences the overlay cross-fades to it and closes the old one. Viewers see no gap.
- **Quick restart**: restarts at a pause between sentences (a few seconds without the avatar, never mid-sentence).
- **Off**: does nothing early; the app just reconnects after the session ends.

The Avatar chip on the Live tab shows the time left in the current session.

## Settings reference

| Setting | What it does |
|---|---|
| Persona ID | Your Anam persona (face + voice). |
| Voice ID override | Speak with another voice than the persona's. |
| Cut-out avatar ID | Green-background avatar for the cut-out look. |
| Max session length (s) | Cap each avatar session (0 = your plan's limit). |
| Before a session hits its time limit / Your plan's session length | See *Avatar session limits and handover*. |
| Personality, Language, Emotion cues | See *The host's personality*. |
| Fast model / Effort | The Claude model for live lines (default `claude-haiku-5-5`, effort `low` for speed). |
| Slow model / Summary every (minutes) | Every few minutes a stronger model writes a short summary of the stream so far (topics, running jokes, regular chatters), so the host remembers the stream. 0 = off. |
| Twitch channel, YouTube live video | See *Chat*. |
| Co-host microphone, Pause the mic while the host is talking | See *Co-host mic*. |
| OBS host / port | Where OBS's WebSocket server is (default `127.0.0.1:4455`). |
| Overlay server port | The local port the overlay page is served on (default 47800). Change it if another program uses it, then copy the overlay URLs again. |
| Open log folder | The app's log file, useful when something goes wrong. |

## Costs

- **Anam**: billed per minute while an avatar session is running, whether the host is talking or not (see
  [anam.ai/pricing](https://anam.ai/pricing)). Test mode uses no Anam minutes. Press **Stop** when you're done.
- **Claude**: each line sends one screenshot (about 1,200 tokens at 1280 px) plus a little text; with the fast model
  this is typically a few cents per hour of streaming. Summaries add a little.
- **YouTube Data API**: free; the daily quota covers about 5.5 hours of streaming with chat (see *Chat*).

## Privacy and security

- **API keys** are stored in Windows Credential Manager, never in files or logs.
- **Screenshots** of your OBS output (or feed windows) are sent to the Claude API only when the host speaks.
- Your **microphone** is only used while *Co-host mic* is on and the avatar runs: its sound goes to the overlay on your
  PC and on to Anam for speech-to-text. Stream Director doesn't record or save it.
- The **overlay server** only listens on your own PC (`127.0.0.1`) and requires the random key in the overlay URL.
- Settings are stored in `%APPDATA%\com.sekvia.streamdirector\settings.json`.
- Found a security problem? Please report it privately: see [SECURITY.md](SECURITY.md).

## Troubleshooting

| Problem | Fix |
|---|---|
| "OBS isn't answering on 127.0.0.1:4455" | In OBS: Tools › WebSocket Server Settings › tick **Enable WebSocket server**. |
| "OBS refused the connection" | Wrong WebSocket password: copy it again from *Show Connect Info*. |
| Overlay chip says *not connected* | Check the Browser Source URL in OBS (copy it again from the OBS setup tab), and that the source is visible. |
| Avatar doesn't appear | Test the Anam key and persona ID in Settings. Add `&debug=1` to the overlay URL to see what the overlay is doing. |
| No sound from the host | Tick **Control audio via OBS** on the Browser Source and check its volume in the OBS mixer. |
| The host doesn't hear me | Settings › Co-host microphone › **Test** with the right mic. *Co-host mic* must be ticked and Test mode off; the Live tab's mic meter should move when you talk. |
| The host answers itself | You're on speakers: turn on **Pause the mic while the host is talking** (or use headphones). |
| Host comments on its own avatar | Make sure you're on version 0.2.0 or newer. |
| Host talks too much / too little | Raise / lower *Min silence* and *Say something after*; raise / lower *Change needed to react*. |
| "Thinking…" but the host stays silent | Look at the log: *nothing new to say* means Claude looked and chose silence. Lower *Say something after* so it fills gaps, or lower *Change needed to react* so smaller changes count. |
| Lines too long | Lower *Max words per line*. |
| Kick chat doesn't connect | See *Chat* (chatroom ID or chat key). |
| "Can't capture" a feed | The window is minimized, closed, or its title no longer contains the text you set. |
| Can't start: port in use | Another copy of the app is running (check the tray), or change *Overlay server port*. |
| Something else | Settings › **Open log folder** and look at `stream-director.log`. |

## Contributing

Want to change the code, run the tests or make a release? See [CONTRIBUTING.md](CONTRIBUTING.md): code layout,
tests, screenshots and icons, and how releases and signed updates work.

## Roadmap

- Captions overlay for what the host says
- OBS actions triggered by the host (switch scenes, show lower thirds)
- Memory that carries over between streams
- Hotkeys

## License

[MIT](LICENSE). The bundled Anam JavaScript SDK (`overlay/vendor/anam.js`) is by Anam AI, MIT licensed; see [overlay/vendor/README.md](overlay/vendor/README.md).
