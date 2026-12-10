# Development

## Layout

| Path | What it is |
|---|---|
| `crates/bridge-core` | The swgoh.gg endpoint catalog and validated ally-code and guild-id types |
| `crates/bridge-transform` | Comlink responses to swgoh.gg response shapes, as pure functions, and the stat and galactic-power calculator |
| `crates/bridge-server` | `bridge-server`: the swgoh.gg paths, served from Comlink. This is what the image runs |
| `crates/bridge-recorder` | `bridge-record`, `bridge-conformance`, `bridge-archive`: record both sides, score the bridge, extract the archive |
| `spec/openapi.yaml` | The bridge's API, for generating clients |
| `data/archive.json.gz` | What only swgoh.gg served, extracted from a capture; shipped in the image |
| `vectors/` | Recorded captures. Not in the repository |
| `Dockerfile`, `compose.yaml`, `compose.dev.yaml` | The image, the sample stack, and an override that builds the image locally |
| `.github/workflows` | `ci.yml` checks every change; `publish.yml` publishes the image |

## Building and testing

```bash
cargo test --workspace
```

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

```bash
COMLINK_URL=http://localhost:3000 cargo run --release -p bridge-server
```

The conformance tests run against the newest capture under `vectors/` and pass with a note when there
is none, which is the case in CI. Third-party crates are declared once in the root `Cargo.toml`;
member crates inherit them.

To run the sample stack with an image built from your checkout:

```bash
COMLINK_APP_NAME=your-tool-name docker compose -f compose.yaml -f compose.dev.yaml up --build --wait
```

## Releasing

`publish.yml` builds `linux/amd64` and `linux/arm64` on runners of each architecture and pushes
`ghcr.io/swgoh-utils/swgoh-gg-bridge`.

- A push to `main` publishes `:edge`.
- A tag `vX.Y.Z` publishes `:X.Y.Z`, `:X.Y` and `:latest`. The tag must match `version` in the root
  `Cargo.toml`, or the workflow stops.

```bash
git tag v0.1.0 && git push origin v0.1.0
```

The first time the image is published, its package on GitHub is private. Make it public once, under
the organization's Packages settings, so `docker pull` works without a login.

## Recording

Recordings are kept out of this repository: `vectors/` is ignored by git apart from the example
targets file. They hold real players' rosters, so think before sharing one.

The recorder exists because swgoh.gg's output is the reference the bridge is tested against, and that
reference disappears when the API does. Record first; build against the recordings.

```bash
cargo run -p bridge-recorder -- --targets vectors/targets.toml
```

`vectors/targets.example.toml` shows the targets format. Without `--targets`, only the nine static
endpoints and the game data are recorded. For each guild the recorder also saves Comlink's
`/playerArena` response for every member, which is what the bridge reads to build that guild. The Comlink side defaults to `http://localhost:3000`
(`--comlink-url` or `COMLINK_URL`); `--skip-gg` and `--skip-comlink` record one side alone.

Each run writes `vectors/<UTC timestamp>/`:

- `manifest.json` lists every request with its status, size and SHA-256, and the game and
  localization versions the capture was taken at.
- `gg/` holds the swgoh.gg responses, `comlink/` the Comlink responses, one gzip file per response.
- Bodies are stored exactly as received. Comlink is recorded with raw enum integers.

A failed request is written to the manifest with its error and does not stop the run. If the error
came with a JSON body, the body is saved as `<name>.error.json.gz`: how swgoh.gg answers for something
that does not exist is part of what the bridge has to reproduce. The command exits non-zero if
anything failed.

Put a guild id that does not exist and an ally code no player has in your targets file, on purpose,
to record those answers from both sides. A run with both reports four failed requests and exits
non-zero; that is the expected result.

### swgoh.gg needs an API key

Without a key, swgoh.gg answers most endpoints with a Cloudflare challenge (`403`,
`cf-mitigated: challenge`). The recorder does not try to get past it. Pass the key the site issued
you as a request header, from the environment so it stays out of shell history:

```bash
GG_HEADER="$SWGOH_GG_API_HEADER: $SWGOH_GG_API_KEY" cargo run -p bridge-recorder -- --targets vectors/targets.toml
```

swgoh.gg also rate-limits. Requests are spaced by `--gg-delay-ms` (default 1000), and a `429` is
waited out for as long as its `Retry-After` asks, up to three times per request.

## Build order

1. Record vectors. Done.
2. The nine static endpoints. Done.
3. `/api/guild-profile/`. Done.
4. `/api/player/`. Done.
5. A native stat and galactic-power calculator, validated against the vectors. Done, and done as
   part of step 4. The plan had been to call the swgoh-stats container first and replace it later.
   No swgoh-stats service was available to build against, and an existing Python stat calculator,
   run unchanged on the recorded roster, differed from swgoh.gg in the last digits of many stats, so
   the native calculator was written straight away and fitted to the recording. The bridge has never
   been run with swgoh-stats.

Not built: a guide for moving a client off the bridge and onto Comlink directly, per language.
Not tested: a JavaScript or C# client; see [CONFORMANCE.md](CONFORMANCE.md#tried-with-an-existing-client).
