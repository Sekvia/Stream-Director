# Security

## Reporting a problem

If you find a security problem in Stream Director, please report it privately rather than in a public issue:
open the repository's **Security** tab and choose **Report a vulnerability**
([direct link](https://github.com/Sekvia/stream-director/security/advisories/new)). Only the maintainers can see it.

Please include what you found, how to reproduce it, and which version you used (Settings › Updates shows it).
You'll get a reply as soon as possible, and credit in the release notes if you'd like it.

## Supported versions

Only the latest release gets fixes. Installed copies update themselves, so fixes reach everyone through the normal
update.

## What is in scope

- The app itself (the Windows program and its settings).
- The local overlay server: it only listens on your own PC (`127.0.0.1`) and needs the random key in the overlay URL.
- How API keys are stored (Windows Credential Manager, never in files or logs).
- The updater: updates are signed, and the app refuses any update that isn't signed with the project's key.
- The release workflow in `.github/workflows/`.

Problems in the services the app talks to (Anam, Claude, OBS, YouTube, Twitch, Kick) should go to those services.
