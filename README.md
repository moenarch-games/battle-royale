# battle-royale

Battle Royale composes one authoritative `mmorpg-core::ZoneSimulation` per match.
Players use the MMORPG's maximum-level classes, legal equipment, real attacks,
guards, spells, projectiles, health and Rapier movement. The mode owns lobby setup,
phases, storm, elimination and winner; `game-server` owns hosting and sessions.

The headless scenario and real two-client WebTransport path work. The shared
MMORPG browser now provides local Battle Royale practice and optional hosted play;
the native mode entrance is not part of this Pages launcher. There is no separate
Battle Royale renderer, inventory or combat engine.

## Play in the browser

Open [Battle Royale Pages](https://moenarch-games.github.io/fantasy-arena/) and select
**Play practice**. This launches the production [MMORPG Pages](https://moenarch-games.github.io/mmorpg/?activity=battle-royale)
client with `?activity=battle-royale`: pick a class and gear, enter the shared fortress,
fight stationary training targets and reset. Practice is local to the browser; no
account, public server, matchmaking or persistent character is needed.

**Hosted match** remains selectable inside the MMORPG arena setup, but requires a
match server supplied by the players. The Battle Royale repository publishes only
this static launcher; the shared MMORPG browser owns rendering, assets, input and
local combat simulation. See [MMORPG's Battle Royale guide](https://github.com/moenarch-games/mmorpg/blob/main/docs/BATTLE_ROYALE.md).

## Character setup and play

Hosts can pass a validated `EphemeralCharacterBuild` to `add_player_with_build`.
The network host admits a standard maximum-level Warden guest; a client can choose
any supported class, appearance and legal equipped catalog items in the waiting
lobby with `MatchCommand::SelectBuild`. Setup is frozen at Drop, and every admitted
life is single-elimination. A subsequent match offers another selection. Match
outcomes never export or overwrite durable MMORPG characters.

Use `MatchCommand::Character(ZoneCommand)` for the actual MMORPG movement, target,
attack, guard, directed-strike and ability intents. Combat requires the Combat
phase. The arena runs the shared zone's timed swings and attack clashes
(`TimedCombat::ARENA`, mmorpg #679). Inventory/class mutations and spirit release are refused, so the shared
MMORPG's PvE resurrection command cannot revive a match elimination. The existing
mobile semantic movement adapter maps its world X/Z intent into shared movement.

The mode keeps its existing deterministic Waiting -> Drop -> Combat -> Finished
shape and integer safe-zone schedule. It asks the shared zone to apply storm damage,
observes actual combat deaths, and freezes gameplay after the winner is decided.
Exact placeholder timing, balance, loot, teams, rewards, drop variants and further
PvP modes remain deferred product choices.

## Ownership

| Concern | Authority |
| --- | --- |
| Character state, equipment, movement, health, combat, abilities and Rapier physics | `mmorpg-core` |
| Lobby build selection, arena content, phases, storm, terminal elimination and winner | `battle-royale-core` |
| Mode envelope around existing MMORPG command/canonical/player codecs | `battle-royale-protocol` |
| Sessions, sequences, ticks, disconnect/reconnect, replay, recovery and multi-match WebTransport hosting | `game-server` |
| Device/binding semantics and reusable mobile overlay editor | `input-bindings` |
| Models, animation, effects, assets and renderer | existing MMORPG browser presentation; no Battle Royale client fork |
| Accounts, matchmaking, parties, rankings and durable rewards | external services outside the match hot loop |

Canonical recovery embeds the whole shared zone plus mode state. Player snapshots
embed its ordinary interest-filtered projection plus public mode metadata. Health
and physical state are never mirrored in a second mode simulation. See
[architecture](docs/ARCHITECTURE.md), [protocol](docs/PROTOCOL.md),
[Decision Atlas](docs/decisions/atlas.md) and [roadmap](ROADMAP.md).

## Run the authoritative host

```sh
BATTLE_ROYALE_CERT_PEM=cert.pem \
BATTLE_ROYALE_KEY_PEM=key.pem \
BATTLE_ROYALE_MATCH_IDS=1,2,3 \
cargo run --locked -p battle-royale-game-server --bin battle-royale-host
```

The host defaults to UDP 4433 and read-only operational status on 8080. Route
`/game/matches/br-0000000000000001` selects match 1. A match id with `:rewind`
(`BATTLE_ROYALE_MATCH_IDS=1,2:rewind`) runs the arena netcode trial's capped server
rewind of attack-against-body hits in that match only (`HitRewind::ARENA_TRIAL`, mmorpg
#680); clashes always resolve in the present. The option changes the match's content
revision, so the browser tells which option it joined. Existing `game-server` welcome,
command, reconnect and snapshot framing surrounds the mode bytes documented in
[the client contract](docs/PROTOCOL.md).

`BATTLE_ROYALE_RECOVERY_DIR` selects a complete hosted recovery bundle. Other knobs:
`BATTLE_ROYALE_PORT`, `BATTLE_ROYALE_STATUS_PORT`, `BATTLE_ROYALE_RECONNECT_GRACE_TICKS`,
`BATTLE_ROYALE_DRAIN_GRACE_MS` and `BATTLE_ROYALE_ROUTE_PREFIX`. Status cannot mutate
gameplay. Brief disconnects do not eliminate; session retirement does.

### Invite mode: a match on your own computer (#61)

`BATTLE_ROYALE_INVITE=1` lets friends on other networks join without a server or an open
router port ([mmorpg #1418](https://github.com/moenarch-games/mmorpg/issues/1418)). Once
serving, each configured match registers a lobby with the `https://moenarch.com` setup
service and attaches `game-server`'s WebRTC host to that same match (direct-first ICE, the
setup service's TURN credentials as fallback); it starts no second tick loop. The host prints
one line per match, `Match 1: lobby <code> — make its invite link at
https://moenarch.com/mmorpg-arena.html?…`; that page makes the shareable link to the MMORPG
browser client. The WebTransport listener binds loopback in this mode, and invite mode does not
combine with `BATTLE_ROYALE_RECOVERY_DIR`. The arena saves nothing, so any lobby participant may
play, up to the lobby's 16 seats. A lobby that ends is replaced and a new line printed.
`BATTLE_ROYALE_WEBRTC_BIND_IP` picks the WebRTC interface (default: the default route's);
`BATTLE_ROYALE_TEST_SETUP_ENDPOINT=http://127.0.0.1:<port>` is for loopback tests only. The
MMORPG repository's `scripts/host-arena.sh` builds and starts this mode in one command.

## Evidence

```sh
cargo test -p battle-royale-game-server --locked --test composed_match
cargo test -p battle-royale-game-server --locked --test hosted_pvp -- --ignored
```

The first exercises real PvP hit, mid-cast canonical continuation, duplicate commands,
host recovery, both players reconnecting, combat elimination and winner. The second
uses real TLS/UDP WebTransport clients against the normal host and requires OpenSSL;
it is explicit network acceptance, excluded from ordinary deterministic tests.

The ordinary 100-character workload checks capacity, bounded canonical/player bytes
and independent deterministic movement/zone continuation. It no longer runs a second
integer player simulator. This is headless correctness evidence: it does **not** prove
100 connected or fully animated combatants. The existing opt-in benchmark now measures
the composed character workload; no new performance threshold or release FPS claim is
introduced. See [benchmark scope](benchmarks/README.md).

## Mobile input boundary

`battle-royale-client` supplies semantic move/look/menu actions through shared
`input-bindings`. Its integer thumbstick quantizer uses a 42% radial dead zone,
diagonal hysteresis and duplicate suppression. Look/menu remain local; actual combat
uses the shared character commands. The MMORPG browser mode already reuses its mobile overlay and rendering; this
repository provides no competing UI stack.

## Foundations

`mmorpg-core` / `mmorpg-protocol`, `game-server` and `input-bindings-core` follow their
`main` branches (owner decision, [MMORPG #1126](https://github.com/moenarch-games/mmorpg/issues/1126));
MMORPG depends on this repository's `main` in turn. The committed `Cargo.lock` fixes the
commit every build uses; updating it (`cargo update`) moves the foundations forward together.

- reusable validation workflow: pinned in `.github/workflows/validate.yml`; Renovate moves the pin
- Performance Evidence contract: `a1b21d34f04e5b3b2324f6c0300459e70380edd2`

The former direct `physics-engine` dependency is removed. Combat and temporary-build
consumer contract tests use the same locked MMORPG revision as the runtime.

## Validation

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo build --workspace --all-features --locked
```

Convention source revision: `6cc05789dab39cee6758b288f83fb48b4ee6dbdb`.
