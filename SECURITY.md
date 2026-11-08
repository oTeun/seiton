# Security policy

## Supported versions

Only the latest release gets security fixes. Seiton tells you when a newer one is out
(Settings > About), and the fix ships as a new release, not as a patch to an old one.

## Reporting a vulnerability

Please do not open a public issue for a security problem. Report it privately through
GitHub instead: **Security > Report a vulnerability** on this repository
([direct link](https://github.com/oTeun/seiton/security/advisories/new)). Include what you
found, how to reproduce it, and the Seiton version and operating system.

You can expect a first answer within a week. Seiton is maintained by one person in their free
time, so a fix can take longer; you will hear how it is going. Once a fix is released, the
advisory is published and you are credited unless you would rather not be.

## What counts

Seiton is a desktop app that runs with your user's rights. Things worth reporting include:

- Leaking the AniList access token (it belongs in the OS keyring only, never in files, logs or
  crash reports), or another program or web page getting hold of it.
- The login listener on `127.0.0.1:47653` accepting a callback it should reject, or being
  reachable from other machines.
- Torrent client credentials (qBittorrent, Transmission and others) stored or sent insecurely.
- Downloaded data (AniList, AniZip, RSS feeds, torrent files, images) that can make Seiton run
  code, write outside its data and download folders, or delete files the user did not choose.
- Release packages that are not what the Release workflow built.

Out of scope: problems that need an attacker who already controls your user account or your
machine, the content of the third-party feeds you choose (Seiton does not host or vet it), and
vulnerabilities in mpv, your torrent client or other programs Seiton starts.
