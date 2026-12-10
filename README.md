# swgoh-gg-bridge

Serves the swgoh.gg API paths from [SWGoH Comlink](https://github.com/swgoh-utils/swgoh-comlink), so
a tool written against the swgoh.gg API keeps working when that API is retired. The tool changes its
base URL and nothing else.

The swgoh.gg API serves processed data: resolved names, computed stats, galactic power. Comlink
serves raw game data. The bridge is the processing in between, run as a container next to Comlink,
the way swgoh-stats is. It works with a client in any language, because the client still speaks HTTP
to the same paths and gets the same JSON.

## Quick start: Comlink and the bridge together

You need Docker with Compose. Download [`compose.yaml`](compose.yaml) and start it with a name for
your tool, which Comlink uses to identify itself to the game:

```bash
curl -O https://raw.githubusercontent.com/swgoh-utils/swgoh-gg-bridge/main/compose.yaml
```

```bash
COMLINK_APP_NAME=your-tool-name docker compose up -d --wait
```

`--wait` returns when both containers report healthy. Then:

```bash
curl http://localhost:3200/api/characters/
```

What the compose file does:

- **Starts Comlink first.** Comlink's health check passes when it is ready to answer.
- **Starts the bridge only once Comlink is healthy.** The bridge then loads the game data it needs
  from Comlink and builds its responses.
- **Marks the bridge healthy when every endpoint can be served.** With Comlink beside it that took 3
  seconds. Until then the endpoints answer `503` with `Retry-After`.
- **Publishes only the bridge.** Comlink is reachable by the bridge alone unless you uncomment its
  `ports` lines.

| Variable | Default | |
|---|---|---|
| `COMLINK_APP_NAME` | none, required | The name Comlink gives the game. Pick one and keep it |
| `BRIDGE_PORT` | `3200` | The port the bridge is published on |
| `BRIDGE_TAG` | `latest` | Which bridge image to run |
| `COMLINK_TAG` | `latest` | Which Comlink image to run |

Put them in a `.env` file next to `compose.yaml` to avoid typing them. To update, pull and restart:

```bash
docker compose pull && docker compose up -d --wait
```

## Next to a Comlink you already run

Put the bridge on the same Docker network as Comlink and tell it where Comlink is. With the network
from Comlink's own instructions (`docker network create swgoh-comlink`):

```bash
docker run -d --name swgoh-gg-bridge --restart always --network swgoh-comlink -e COMLINK_URL=http://swgoh-comlink:3000 -p 3210:3200 ghcr.io/swgoh-utils/swgoh-gg-bridge:latest
```

- Comlink's instructions publish Comlink on port 3200 of the host, so this publishes the bridge on
  3210. Use any free port.
- The bridge can be started before Comlink. It retries after 1, 2, 4 and 8 seconds and then every
  15 until Comlink answers.
- **If your Comlink has `ACCESS_KEY` and `SECRET_KEY` set, give the bridge the same two values**, as
  swgoh-stats needs. It then signs its requests the way Comlink expects. Add
  `-e ACCESS_KEY=... -e SECRET_KEY=...`, or better, `--env-file` with a file that holds them.
- To add the bridge to a compose file you already have, copy the `swgoh-gg-bridge` service from
  [`compose.yaml`](compose.yaml).

## Pointing your tool at it

Replace `https://swgoh.gg` with the bridge's address. Paths and response bodies stay the same, with
or without the trailing slash. No API key is needed; a key header your tool still
sends is ignored.

| Path | |
|---|---|
| `/api/units/`, `/api/characters/`, `/api/ships/` | Every character and ship |
| `/api/gear/` | Every gear piece |
| `/api/abilities/` | Every ability |
| `/api/stat-definitions/` | The stat ids and names |
| `/api/datacron-sets/`, `/api/datacron-templates/`, `/api/datacron-affix-template-sets/` | Datacrons, retired sets included |
| `/api/player/<ally_code>/` | A player's profile, units with computed stats and galactic power, mods and datacrons |
| `/api/guild-profile/<guild_id>/` | A guild and its members |

Four things a tool may notice:

- **Players and guilds are fresh.** swgoh.gg served its last sync, sometimes hours old. The bridge
  reads the game when asked and keeps the answer for five minutes. `last_updated` and `last_sync` are
  when the bridge read it.
- **Links and image URLs in the responses still point at swgoh.gg.** They are reproduced unchanged
  and work for as long as `swgoh.gg` and `game-assets.swgoh.gg` do.
- **New units lack three fields until the archive is rebuilt.** `power`, `ability_classes` and
  `made_available_on` existed only on swgoh.gg, so they come from a file shipped in the image.
- **Only the API is replaced.** swgoh.gg's web pages are not.

The full list of differences, and how closely each endpoint was checked against swgoh.gg, is in
[docs/CONFORMANCE.md](docs/CONFORMANCE.md).

## Images

`ghcr.io/swgoh-utils/swgoh-gg-bridge`, for `linux/amd64` and `linux/arm64`.

| Tag | |
|---|---|
| `latest` | The newest release |
| `X.Y.Z`, `X.Y` | One release, or the newest patch of a minor version |
| `edge` | The current `main` branch |

The image is about 60 MB, runs as a non-root user and holds the binary and the archive, nothing else.
It needs no volume. Expect about 200 MB of memory in use, more while it loads game data.

## Settings

All are environment variables.

| Setting | Default | |
|---|---|---|
| `COMLINK_URL` | `http://localhost:3000` | Where Comlink is |
| `BRIDGE_LISTEN` | `0.0.0.0:3200` | Address and port to listen on inside the container |
| `BRIDGE_LOCALE` | `ENG_US` | Language of names and descriptions. Only `ENG_US` has been checked against swgoh.gg |
| `BRIDGE_REFRESH_SECS` | `300` | How often to ask Comlink whether the game version changed |
| `BRIDGE_GUILD_TTL_SECS` | `300` | How long a guild profile is served before Comlink is read again |
| `BRIDGE_PLAYER_TTL_SECS` | `300` | The same, for a player |
| `BRIDGE_PLAYER_CACHE_ENTRIES` | `64` | Most players remembered at once; a full roster's response is about 3 MB |
| `BRIDGE_COMLINK_CONCURRENCY` | `8` | Most player and guild lookups in flight to Comlink at once |
| `ACCESS_KEY`, `SECRET_KEY` | empty | Comlink's keys, when Comlink requires signed requests. Set both or neither |
| `BRIDGE_ARCHIVE` | `/data/archive.json.gz` in the image | The file of swgoh.gg-only data. Without it those fields are empty |
| `RUST_LOG` | `info` | Log level |

## Health and start-up

| | |
|---|---|
| `GET /readyz` | `200` once every endpoint can be served, `503` before |
| `GET /healthz` | `200` whenever the process is up |
| `/bridge-server --check` | Exits 0 when `/readyz` is `200`. The image's `HEALTHCHECK` and the compose file run this, because the image has no shell or `curl` |

On start the bridge asks Comlink for only the game-data collections it needs (about 120 MB, not the
full 350 MB), builds the nine static responses and the lookups the player and guild endpoints need,
and serves static requests from memory. It then checks Comlink's `/metadata` on the refresh interval
and rebuilds only when the game or localization version changes. If a rebuild fails it keeps serving
the previous version, and stays healthy.

- Static responses carry `ETag` and `X-Game-Version`. A request with a matching `If-None-Match` gets `304`.
- Errors are RFC 9457 problem documents: `400` for a malformed ally code or guild id, `502` when
  Comlink could not supply a guild or player, `404` for a path swgoh.gg never had. The exceptions are
  a guild or a player that does not exist: each gets swgoh.gg's own `404` body, and the two differ.

### Guild profiles

A guild profile is read from Comlink when it is asked for: one `/guild` call, then one `/playerArena`
call per member for the ally code, fleet arena rank and skill rating that Comlink's guild data lacks.
For a full guild that is 51 calls. Against a Comlink on the local network the first request took 1.2
seconds; the response is then kept for `BRIDGE_GUILD_TTL_SECS` and served from memory.

- Requests for the same guild that arrive together share one read of Comlink.
- `Cache-Control: max-age` tells the client how long the bridge will keep serving the same response.
- If any member cannot be looked up after one retry, the answer is `502` and nothing is cached, because
  swgoh.gg's response always has every member's ally code.
- Up to 2,000 guilds are remembered at once.

Every lookup reaches the game's servers through Comlink. Raising `BRIDGE_COMLINK_CONCURRENCY` makes a
cold guild faster and makes a burst of different guilds harder on Comlink.

### Players

A player is one Comlink `/player` call, about 4 MB for a full roster. The bridge resolves it against
game data and computes every unit's `stats`, `stat_diffs` and `power`. Against a Comlink on the local
network the first request for a 416-unit roster took 1.1 seconds and returned 3.1 MB; the response is
then kept for `BRIDGE_PLAYER_TTL_SECS` and served from memory in about a millisecond.

- `123456789` and `123-456-789` are the same player and share one cached response.
- Requests for the same player that arrive together share one read of Comlink.
- An ally code no player has gets swgoh.gg's own answer: `404` with `{"error":"Player 123456789 not found"}`.
  So does a code with a zero in it, which the game never issues and Comlink refuses to look up;
  swgoh.gg's answer for such a code was not recorded.
- A Comlink failure is a `502` and is not cached.

## The API description

`spec/openapi.yaml` has a schema for every response: the static endpoints, the guild profile, the
player, and the two `404` bodies, with nullable fields marked. Use it to generate a typed client. To check it still describes what swgoh.gg
sent, error responses included, run this against your own recordings:

```bash
uv run spec/validate.py
```

## More

- [docs/CONFORMANCE.md](docs/CONFORMANCE.md): how closely each endpoint matches swgoh.gg, how stats
  are computed, and the deliberate differences.
- [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md): building from source, the repository layout, releasing
  an image, and recording swgoh.gg for conformance.

## Disclaimer

This project is not affiliated with swgoh.gg, Capital Games or Electronic Arts. It is provided as-is.
Every request it serves reaches the game's servers through Comlink, so Comlink's guidance on rate
limits and the game's terms of service applies to you.

## Licence

[MIT](LICENSE)
