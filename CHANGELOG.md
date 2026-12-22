# Changelog

The newest version is at the top. The section for a version is shown in the app's update banner and on the
GitHub release, so write it for users.

## 0.4.5

- The host now says chatters' names the way a streamer would: no numbers or symbols, and only part of the name if it's long. `Ivan_BG1987` becomes "Ivan", `xX_Sl4yer_Xx` becomes "Slayer". The app shortens the name before the host ever sees it, so it no longer depends on instructions in the preset.
- If a name can't be said at all (like `user8472910`), the host answers without a name.
- Names mentioned inside chat messages are shortened too. The chat log in the app still shows full names.
- If you added your own instructions about names or numbers to a preset, you can remove them.

## 0.4.4

- New preset setting, *Topics & tone*: Family-friendly (clean, heated topics kept short), Open (the default: talks about whatever chat brings up, politics and religion included, directly and fairly) or Mature 18+ (blunt opinions, strong language, dark humour). Each preset has its own.
- The host no longer keeps saying it won't go into politics (or any other topic). At every level it never announces what it won't talk about and never repeats a refusal; it just answers something else.
- To give the host your views, write them in the personality (Settings) or the preset's style.

## 0.4.3

- *Picky about speaking* has a new step between Normal and Selective: **Reserved**. The host speaks when something new or noteworthy happens or chat has something worth answering, and lets small or repetitive things pass. Presets set to Selective stay Selective.

## 0.4.2

- New preset setting, *Picky about speaking*: Talkative (always says something), Normal (stays quiet only when there's nothing new; the default, same as before) or Selective (speaks only when it's genuinely interesting). Each preset has its own. *Say something after* still makes the host fill long silences.

## 0.4.1

- Fixed: the host could go quiet for a long time. When it looked at the screen and had nothing to say, it didn't count that picture as seen, so it kept re-checking the same picture every few seconds and saying nothing (the "Speaking…" chip kept flashing). Now it waits for something new on screen.
- Fixed: *Say something after* now counts from the last thing the host actually said, so the host really does fill long silences.
- The host is told to stay silent only rarely; a short remark is usually better.
- The status chip now says **Thinking…** while the host waits for its words and **Speaking…** while it talks.
- The log tells you when the host looked at something and decided there was nothing worth saying.

## 0.4.0

- Co-host mic, much easier: pick your microphone in Settings › Co-host microphone (press Test to check it). OBS no longer needs to be started with `--enable-media-stream`; you can remove it from your OBS shortcut.
- The mic is shared: OBS, Discord and other apps keep using the same mic at the same time.
- The Live tab shows a mic meter while the host listens.
- New option, off by default: *Pause the mic while the host is talking*. Only for speakers instead of headphones: it stops the avatar's own voice from going back into your mic, so the host doesn't answer itself.

## 0.3.4

- Presets tab: a short note under the buttons explains that changes take effect as soon as you press *Save preset*, even while the director is running. No need to stop and start.
- The "Preset saved" message now tells you whether the change is live right now, or saved for later because the Live tab is running a different preset.

## 0.3.3

- New look: Stream Director has its own logo, on the app window, the taskbar, the tray, the installer and the desktop shortcut. The app's highlight colour now matches it.
- Presets tab: *Change needed to react* and *Chat share target* are now sliders. Under each one, a short explanation tells you what it does with the algorithm you picked, and says so when an algorithm doesn't use it. Chat share shows as a percentage (e.g. 40% chat · 60% screen).
- The README on GitHub now has the logo and screenshots of every tab.

## 0.3.2

- YouTube: enter your channel once (e.g. `@yourchannel`) instead of a new video link every stream. When you press Start, the app finds your live stream by itself, waits if you're not live yet, and follows you to your next stream.
- Chat tick boxes on the Live tab: choose which chats to read this stream (YouTube, Twitch, Kick). A platform that's switched off isn't contacted at all.
- YouTube chat is checked every 10 seconds, so the free API quota lasts about 5.5 hours of streaming a day. The log shows the numbers.

## 0.3.1

- Kick chat: enter your Kick channel in Settings › Chat and the host reads and answers Kick chat too. No login needed.
- Messages that are only emotes are no longer treated as questions for the host.

## 0.3.0

- Automatic updates: Stream Director checks for new versions and installs them with one click (only while the director is stopped). Updates are signed and verified.
- Settings › Updates shows your version and lets you check manually.
- Seamless avatar session handover before Anam's time limits (Auto / Seamless / Quick restart / Off).
- The host waits for the avatar to be live before speaking, and never comments on its own avatar.
- Livelier, less repetitive lines.
