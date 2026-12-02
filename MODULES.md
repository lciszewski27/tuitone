# tuitone modules (`.arch`, QuickJS) — authoring guide

Compatible with **ArchiveTune MODULES.md, API v1**: the same `.arch` ZIP format, manifest schema, `module.exports` API, and host limits. Modules written for ArchiveTune (e.g. Tidal/Qobuz-style audio providers from [ArchiveTuneModules](https://github.com/rukamori/ArchiveTuneModules)) load in tuitone unchanged, except for attestation (below).

## Package format

Standard ZIP with exactly these root entries (case-sensitive):

```
my-provider.arch
├── manifest.json
├── provider.js
└── icon.png        (optional)
```

Limits: package ≤ 4 MiB, `manifest.json` ≤ 128 KiB, `provider.js` ≤ 3 MiB, `icon.png` ≤ 256 KiB (real PNG). No directories, no nested paths, no extra files. `sha256` in the manifest is the lowercase hex SHA-256 of the exact `provider.js` bytes.

## Manifest

Same schema as ArchiveTune: `format: "archivetune.module"`, `formatVersion: 1`, `apiVersion: 1`, `entry: "provider.js"`, `module.{id,name,version,capabilities,settings,...}`.

- `module.id`: stable, `[a-z0-9][a-z0-9._-]{0,127}`.
- `capabilities`: must include `searchTracks`+`getTrackStreamUrl` for audio, or at least one of `getLyrics`/`getTrackMetadata`/`getCanvas`.
- `requiredRuntimeFeatures`: tuitone supports `fetch@1`, `settings@1`, `streamResolution@1`, `packagedIcon@1`, `qualityOptions@1`, `songContext@1`, `downloadSegments@1` and `preparedContext@1` (ArchiveTune extension runtime). `signedSession@3`/`sessionGrant@1` are recognized but signed-session requests are not implemented; `appAttestation@1` is rejected — there is no Android Keystore on desktop, so attested modules cannot run here.
- `settings`: typed fields (`text`/`password`/`number`/`integer`/`boolean`/`select` + ArchiveTune aliases). Required fields block resolution until configured.

Validate locally:

```sh
tuitone package ./my-provider ./my-provider.arch
tuitone check ./my-provider.arch
tuitone module-test ./my-provider.arch "Song - Artist"
```

## JavaScript entry point

CommonJS, single file (bundle everything, no `require` of relative files):

```js
module.exports = { searchTracks, getTrackStreamUrl };
```

Runs in QuickJS (rquickjs) with a fresh Runtime per call (isolation). Top-level code should only define functions. Global state may survive calls while an engine is retained, but engines can be dropped after failures — never rely on persistence.

## ArchiveTune extension packages

Packages that use ArchiveTune's extension runtime (`registerExtension(...)`) work
when the manifest has `"runtime": "extension"` (or uses the extension-only
runtime features below). Instead of `getTrackStreamUrl`, the script registers a
`download` method; tuitone adapts it to the normal stream resolver:

```js
registerExtension({
  initialize(settings) { /* flat, typed setting values */ },
  searchTracks(query, limit, { song }) { /* ... */ },
  download(trackId, quality, outputPath, onProgress, options) {
    // Return a direct URL with file.download(...) or a DASH/HLS manifest with
    // file.downloadSegments(...).
  }
});
```

Extension declarations map to native capabilities: `download` supplies
`getTrackStreamUrl`, and `searchTracks` is required for audio playback.
`initialize` is called before every search/resolve, so settings are never stale.
Track results may use `name`, `track_id`, `album_name`, `duration_ms`, and a
singular `artist`; they are normalized during matching.

`file.download(url, path, { headers })` records a progressive transfer.
`file.downloadSegments(urls, path, { headers })` works exactly like ArchiveTune:
tuitone records DASH/HLS manifests fetched by the module during resolution and
matches the first segment/init URL against the original manifest. Relative
segment URLs/key URIs are made absolute so mpv can play the manifest from a local
cache file. A list of segment URLs without a captured manifest is rejected.
Extension `fetch`, `http`, `storage` (typed JSON), `crypto.getRandomValues`,
`utils`, `matching`, and `file.exists/delete` host bindings are available;
`appAttestation` and signed sessions are not usable on desktop.

## Track search

`searchTracks(query, limit, context)` — `query` is `"Title - Artist"`, `limit` is currently `10`. Return an array of tracks or `{ tracks: [...] }`. Throw on transport/auth/parse failures (don't disguise them as empty results).

Track fields: `id` (required), `title` (`name` alias OK), `artists` (array of strings preferred; `{name}` objects and singular `artist` accepted), `album` (string or `{title,name}`), `duration` (secs) / `durationMs` (takes precedence), `explicit` (bool), `isrc`.

tuitone matches like ArchiveTune: title/artist agreement wins; live/remix/cover/acoustic/instrumental/remaster markers must agree; weak matches are rejected.

## Stream resolution

`getTrackStreamUrl(trackId, quality, context)` — `trackId` is your provider ID; `context.track` is the selected candidate; `context.song` is the tuitone song being resolved (read-only, always present: `id/title/artists/album/duration/query/...`); `context.settings` holds typed values.

Return:

```js
{
  url: "https://...",            // required, absolute http(s), no userinfo
  headers: { "Authorization": "Bearer ..." },
  mimeType: "audio/flac",
  codecs: "flac",                // `codec` alias OK
  bitrate: 1411000,              // bits/sec
  sampleRate: 96000,
  expiresInSeconds: 300,         // or expiresAtMs
  variant: "lossless"            // stable identity of the encoding
}
```

`streamUrl`/`streamHeaders`/`requestHeaders`/`expiresAt`/`expiresIn` aliases are accepted. Return real audio or a supported manifest (progressive/HLS/DASH) — never a webpage. FLAC means a real FLAC resource, not a label.

## Lyrics / metadata / canvas

- `getLyrics(song, context)` → `{ format: "lrc"|"syllable"|"ttml"|"plain", lyrics/text, author?, sourceUrl? }` or an array of up to 8 alternatives. Called in priority order before built-in providers.
- `getTrackMetadata(song, context)` → `{ title, album, artists, genres, bpm, isrc, artworkUrl, ... }` shown in the media info sheet.
- `getCanvas(song, context)` → looping video for the player background.
- `onPlaybackError(error, context)` → `"retry"` (max 2/song/module), `"fallback"` (skip module for 10 min), `"fail"` with message, or default handling.

## Host APIs and limits

| API | Notes |
|---|---|
| `fetch(url, options)` | HTTP(S), method/headers/body/signal. Sync transport under the hood; `await fetch(...)` works. Check `response.ok` before parsing. No cookie jar. |
| `Headers`, `URL`, `URLSearchParams` | Minimal polyfills backed by Rust (`url` crate). |
| `TextEncoder`, `TextDecoder`, `atob`, `btoa` | UTF-8 via Rust base64. |
| `Blob`, `FormData` | Minimal; FormData posts as urlencoded. |
| `setTimeout`/`clearTimeout` | One-shot, ≤15s, drained after the call. No interval API. |
| `console` | `log/info/warn/error/debug` → `tracing::debug`. |
| `AbortController` | `signal.aborted` is honored at fetch start. |
| `appAttestation` | Always throws `ATTESTATION_NOT_DECLARED`. |

Limits: 15 s per module (search+match+resolve), 30 s whole chain, QuickJS 32 MiB / 1 MiB stack, 8 MiB request/response bodies, 8 concurrent HTTP requests. Bodies are buffered — never download audio through `fetch`; return the playable URL instead.

## Settings example

```json
"settings": {
  "apiToken": {
    "type": "password", "label": "API token",
    "description": "Your own account token.",
    "defaultValue": null, "required": true, "secret": true
  },
  "quality": {
    "type": "select", "label": "Audio quality",
    "defaultValue": "lossless",
    "options": [
      { "label": "Lossless", "value": "lossless" },
      { "label": "Hi-Res", "value": "hires" }
    ]
  }
}
```

Settings arrive as `context.settings.<key>.value` (typed JSON; `quality` is also passed as the 2nd arg of `getTrackStreamUrl`). Configure in `<id>.settings.json` next to the `.arch`. Per-module enable/disable is toggled from Settings → **Tab** to the module pane → Enter, and is stored as an empty `<id>.disabled` marker next to the package.

## Configuring credentials (secrets)

Each installed module reads its values from a JSON file next to its `.arch`:

```
~/.local/share/tuitone/modules/<module-id>.arch
~/.local/share/tuitone/modules/<module-id>.settings.json
```

The file is a flat object: **setting key → typed JSON value**. Types follow the manifest:

| Manifest `type` | JSON format | Example |
|---|---|---|
| `text` (aliases: `string`, `url`) | string | `"username": "john"` |
| `password` | string (never printed back, never logged) | `"apiToken": "eyJhbGciOi…"` |
| `number` / `integer` | JSON number | `"retries": 3` |
| `boolean` (aliases: `switch`, `toggle`, `checkbox`) | `true` / `false` | `"losslessOnly": true` |
| `select` (aliases: `selector`, `dropdown`, `list`) | exactly one of the option `value`s | `"quality": "hires"` |

Example file for a Tidal-style module:

```json
{
  "apiToken": "eyJhbGciOi…your-token…",
  "quality": "hires"
}
```

Rules:

- `required: true` settings that are `null`/missing **block playback** for that module (tuitone skips it and tries the next provider).
- `secret: true` (and every `password` field, plus keys looking like token/password/secret/cookie/authorization) is **never printed or logged** — CLI and logs show `(set, hidden)`.
- Key names must match the manifest exactly (case-sensitive).
- You can edit the file by hand or use the CLI (values are parsed as JSON, otherwise stored as a plain string):

```sh
tuitone modules                                   # installed IDs
tuitone module-config <id>                       # list settings, types, current values
tuitone module-config <id> apiToken              # show one (secrets stay hidden)
tuitone module-config <id> apiToken 'my-token'   # save a secret
tuitone module-config <id> quality '"hires"'     # save a select option (JSON string)
tuitone module-config <id> losslessOnly true      # save a boolean
```

Never commit a filled `.settings.json` anywhere — it holds your private credentials.

## Security notes

- tuitone verifies ZIP structure, size limits, PNG header, and both `sha256`/`iconSha256` — but the checksum is **not** a signature. Anyone can re-pack a modified module.
- Modules are third-party JS with network access. Inspect `provider.js` (unzip the `.arch`) before installing, keep credentials in settings (never in the package), and prefer modules from sources you trust.

## Demo module

See [modules/example/](example/) — `searchTracks` + `getTrackStreamUrl` + `getLyrics`, works offline, exercises `fetch`/`URL`/`settings`/`songContext`. Pack and test with the three commands at the top of this file.
