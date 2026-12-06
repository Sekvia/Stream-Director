# Changelog

The newest version is at the top. The section for a version is shown in the app's update banner and on the
GitHub release, so write it for users.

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
