# How close the bridge is to swgoh.gg

The bridge was built against recordings: swgoh.gg's responses and Comlink's, captured in the same
run. This page is what those recordings showed. The recordings themselves are not in this repository,
because they hold real players' rosters and a guild's member list; see
[DEVELOPMENT.md](DEVELOPMENT.md) for how to make your own.

## The static endpoints

`bridge-conformance` builds every static endpoint from a capture's Comlink side and compares it with
the swgoh.gg side, record by record and field by field. `6` and `6.0` count as different.

```bash
cargo run -p bridge-recorder --bin bridge-conformance
```

Against all three captures (`20261210T173353Z`, `20261210T183536Z` and `20261210T194423Z`, game version
`0.41.1`), every field of every static record matches.

| Endpoint | Records | From Comlink | From the archive | Same bytes as swgoh.gg |
|---|---:|---|---|---|
| `/api/units/` | 422 | 18 of 21 fields | `ability_classes`, `made_available_on`, `power` | Only its own capture |
| `/api/characters/` | 352 | 13 of 15 fields | `ability_classes`, `power` | No: `ability_classes` order |
| `/api/ships/` | 70 | 11 of 13 fields | `ability_classes`, `power` | No: `ability_classes` order |
| `/api/gear/` | 721 | All fields | | No: ingredient order |
| `/api/abilities/` | 1,908 | All fields | | No: swgoh.gg repeats 11 records |
| `/api/stat-definitions/` | 62 | All fields | | Yes |
| `/api/datacron-sets/` | 38 | 10 records | 28 retired sets | Yes |
| `/api/datacron-templates/` | 119 | 38 records | 81 retired templates | Yes |
| `/api/datacron-affix-template-sets/` | 1,124 | 906 records | 218 retired sets; `short_description` | Yes |

Read the archive column with care: `bridge-conformance` scores a capture with the archive built from
that same capture, so those values match by construction. The Comlink column is what the transforms
actually derive. Run `bridge-conformance --no-archive` to score that alone.

One check is independent: the archive built from the second capture holds the same values as the one
built from the first, an hour earlier. The only difference is the order of `ability_classes`, which
swgoh.gg shuffles on every response. That is also why `/api/units/` matches byte for byte only against
the capture its archive came from.

### The player

The third capture holds three players of one guild from both sides. The stat rules were worked out on
the first of them; the other two, the guild's smallest roster and a middling one, were recorded
afterwards to test the rules on rosters they had never seen.

| | First roster | Second | Third |
|---|---:|---:|---:|
| Units | 416 | 414 | 416 |
| Mods | 2,064 | 1,201 | 2,058 |
| Datacrons | 77 | 40 | 38 |
| Profile, 42 fields | All but `last_updated` | All but `last_updated` | All but `last_updated` |
| `power` and `stat_diffs` | Every unit | Every unit | Every unit |
| `stats` | Every unit | 386; 28 differ only by `null` | 414; 2 differ only by `null` |
| Every other field | Match | Match, but for two orders | Match, but for one order |
| Same bytes as swgoh.gg | Yes | No | No |

For the first roster the bridge's response is the bytes swgoh.gg sent, once `last_updated` is set to
swgoh.gg's. That means more than the same values: keys in the same order, numbers written the same
way (`343`, never `343.0`), and every computed stat equal to the last bit of its floating-point
value. An ally code no player has gets the same status and body as swgoh.gg.

The other two rosters differ only in three places where swgoh.gg's response records its own history,
not the player's state. Two units with the same level, gear and mods can differ in them, so nothing
computed from Comlink can reproduce them. `bridge-conformance` counts them and sets them aside, and
the conformance test requires everything else to match:

- **`null` stats.** On 30 of 1,246 units swgoh.gg sent `null` for a stat nothing gives the unit
  (Health Steal on a character with no source of it, for example). On every other unit it sent `0`
  for the same case. The bridge always sends `0`.
- **`mod_set_ids` order.** For 1,238 units the sets are in the order they first appear among the
  unit's mods sorted by id, which is what the bridge sends. For 8 they are in slot order.
- **Mod order.** swgoh.gg lists mods by id, except that 14 of the second roster's 1,201 come after all
  the others, which looks like the order its database first saw them. The bridge lists them by id.

Profile values such as `guild_raid_won` and `pve_battles_won` move between swgoh.gg's sync and the
Comlink read when the player has played in between, as they did in the second capture. The
conformance test allows those to differ and requires them to have the same type.

What three end-game rosters from one guild could not settle:

- **A ship whose crew is not all owned.** The bridge counts the crew members the player has. No such
  ship was in the recordings.
- **A new account.** The recordings include a few under-developed units (one at five stars, level 41,
  gear 7, which matched) but no roster made of them.
- **A player with no guild, or no Grand Arena league.** The bridge sends an empty `guild_id` and `null`
  league fields; swgoh.gg's values are unknown.

### How the stats are computed

Comlink says what a unit is: level, stars, gear, relic, mods. What it can do has to be worked out
from the game's stat tables, the way the game client does. `crates/bridge-transform/src/calc.rs` does
that, in the order swgoh.gg does it, because the order decides the last bits:

1. Base stats for the gear level, plus each fitted gear piece, plus the relic level's stats.
2. Strength, Agility and Intelligence grow per level, by the unit's stars and relic level.
3. Health, damage, armor, resistance and critical rating follow from those three.
4. A relic's Mastery adds to the stats its role's table names.
5. Mods are added: flat values as they are, percentages as a share of the stat before mods, and set
   bonuses once per complete set and once more if the whole set is at level 15.
6. A ship gets its base stats plus a contribution per point of its crew's rating.
7. Armor, resistance and critical rating are turned into the percentages the game shows.

Galactic power is a sum of table lookups (level, stars, gear, abilities, mods, relic) times 1.5; a
ship's is its crew's power scaled by its stars and crew size.

swgoh.gg's presentation is reproduced as it is, quirks included: stats 2, 3 and 4 hold growth per
level instead of Strength, Agility and Intelligence; Dodge, Deflection and the four avoidance stats
are always `0`; and a capital ship has `0` Health, Protection, Armor and Resistance.

Each game value is divided by 10^8 before it is added to anything. Adding the game's integers first
gives the same number on paper and a different one in floating point: growth of 8.2 per level from
stars plus 15.6 from a relic is `23.799999999999997` when each is scaled first and `23.8` when the
integers are added first. Over 85 levels the first rounds down to one point less, and that is the
value swgoh.gg has.

### The guild profile

The second capture holds one guild from both sides, with the member lookups the bridge makes.

| | Fields | Result |
|---|---:|---|
| Guild | 15 | 11 match. 4 moved: `galactic_power`, `avg_galactic_power`, `avg_fleet_arena_rank`, `last_sync` |
| Each of 50 members | 15 | 13 match on all 50, `ally_code` included. `last_activity_time` moved for 29, `galactic_power` for 1 |
| Unknown guild | | Same status and body as swgoh.gg: `404`, an envelope with `data: null` |

The fields that moved are not errors. swgoh.gg serves a snapshot, in this capture one taken 36 minutes
before Comlink was read, and members had played in between. The conformance test requires every other
field to match and the moved ones to have the same type.

Three things one guild could not settle:

- **Rounding of the two whole-number averages.** `avg_galactic_power` and `avg_skill_rating` were below
  `.5` in both captures, so rounding down and rounding to nearest give the same answer. The bridge
  rounds down.
- **A member with no Grand Arena league.** Every member here had one. The bridge sends `league_name` and
  `league_frame_image` as `null` for such a member; swgoh.gg's value is unknown.
- **A member whose title or portrait the game data does not list.** The bridge sends an empty title and
  a `null` portrait.

The rules were learned from one capture at one game version. A rule that held for all 422 units today
can still be wrong for a unit released tomorrow; a second capture after a game update is the real test.

### The archive

Three kinds of data exist only on swgoh.gg's side, so the bridge reads them from `data/archive.json.gz`:

- **Retired datacron sets.** Comlink's game data holds only the sets that are live. swgoh.gg serves 38
  sets; Comlink has 10.
- **swgoh.gg's own labels.** `ability_classes` on units and `short_description` on datacron affixes
  appear nowhere in the game data.
- **`made_available_on` and `power`.** Release dates are swgoh.gg's records. `power` is galactic power at
  maximum investment. The calculator could compute it, but what swgoh.gg counts as maximum has not
  been worked out, so it still comes from the archive.

A unit released after the archive was built gets `power: 0`, `ability_classes: []` and
`made_available_on: null` until the archive is rebuilt. Rebuilding needs swgoh.gg, so the archive
stops growing when the API goes away:

```bash
cargo run -p bridge-recorder --bin bridge-archive
```

### Deliberate differences from swgoh.gg

- **Ultimates are listed once.** swgoh.gg returns each Galactic Legend's ultimate twice, as two
  identical records. The bridge returns it once, so `/api/abilities/` has 1,908 records, not 1,919.
- **Two lists come in another order.** swgoh.gg returns `ability_classes` in a different order from one
  unit endpoint to the next, and gear ingredients in an order the game data does not explain. The
  bridge has the same items; a client must not depend on their position.
- **`url` and image links still point at swgoh.gg.** They are reproduced unchanged, so they work for as
  long as `swgoh.gg` and `game-assets.swgoh.gg` do.
- **A guild or player is fresher than swgoh.gg's.** swgoh.gg serves its last sync, which can be hours
  old. The bridge reads the game on request and keeps the result for five minutes by default.
  `last_sync` and `last_updated` are when the bridge read it.
- **A player's stats are never `null`, and two orders are fixed.** See "The player" above.

Everything else is identical down to how the JSON is written. swgoh.gg writes the static endpoints
and the guild with non-ASCII characters as `\uXXXX` and keys in a fixed order, and the player with
raw UTF-8, sorted keys and whole numbers without a fraction. The bridge does the same for each.

## Tried with an existing client

One existing client has been pointed at the bridge: a Python Discord bot that reads swgoh.gg through
`httpx` and `pydantic`. Its own code ran unchanged against the container, with only the base
URL swapped in memory, and each result was compared with what the same code makes of swgoh.gg's
recorded response.

| What the client does | Result |
|---|---|
| Read three players (`/api/player/<ally>`, no trailing slash) | Same league, division, skill rating and arena ranks as from swgoh.gg. 0.7 to 1.7 seconds each, inside its 15-second timeout |
| Read the guild (`/api/guild-profile/<id>`, no trailing slash) | Same name and averages, except the two that had moved since the recording |
| Missing player, missing guild | `404`, which it maps to its "rejected" error, as with swgoh.gg |
| Bridge still loading, bridge unreachable | `503` or no connection, which it maps to its "unavailable" error and carries on without the data |
| Build an omicron index from `/api/abilities` | 243 entries, identical |
| Build datacron set names and affix labels | 38 and 494 entries, identical |

What it showed about moving a client over:

- **The base URL was not a setting.** It was a constant, and the same constant builds the client's
  links to swgoh.gg's web pages. A client like this needs a one-line change before it can be
  repointed, and the links must keep their own base.
- **The API key is no longer needed, but the client may insist on one.** This one only switches its
  swgoh.gg features on when a header name and key are both set. The bridge ignores the header.
- **swgoh.gg redirects a path without its trailing slash; the bridge answers it directly.** A client
  that follows redirects sees no difference.
- **The sync time stops meaning "how stale is this".** The client shows `last_updated` so a reader can
  see swgoh.gg's lag. From the bridge it is the moment of the request.
- **The average galactic power differs by timing, not by formula.** swgoh.gg's `avg_galactic_power`
  is the sum of its members' galactic power divided by the member count, rounded down, and so is the
  bridge's. In the capture three members had a different galactic power on the two sides, 578 in
  total, which is the whole difference.
- **The average fleet rank could not be checked the same way.** swgoh.gg had 12.2 where Comlink's
  ranks at capture time average 12.14. swgoh.gg's response does not list the ranks it averaged, and
  fleet ranks change by the minute, so timing is the likely cause but is not shown.
- **Two things the client uses are outside the API** and stop when the site does: its links to
  swgoh.gg pages and the icons it downloads from `game-assets.swgoh.gg`.

Not tried: a JavaScript or C# client, the bot running end to end against the bridge, and the bot's
build tools writing their catalogs from it (only the helper functions they call were compared).
