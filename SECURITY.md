# Security policy

## Reporting a problem

Please do not open a public issue for a security problem. Report it privately through [GitHub's private vulnerability reporting](https://github.com/imjustprism/blazify/security/advisories/new).

Say what is affected, how to reproduce it and what an attacker could do with it. You will get an answer within a week.

## In scope

- Leaks of tokens, the Soloist API key or the client id, through logs, files, URLs or error messages.
- The local sign-in callback on `127.0.0.1:8898` and the loopback socket to Soloist.
- Malformed replies from Spotify, Soloist or the webview that crash or hang blazify, or make it use unbounded memory.
- Paths or SQL built from outside input.

## Out of scope

- Problems in Spotify's own services, Soloist or the Web Playback SDK. Report those to Spotify.
- Anything that needs an attacker who already controls your Windows account.

## Supported versions

Only the latest commit on `main` gets fixes.
