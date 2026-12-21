#![forbid(unsafe_code)]

use battle_royale_core::{
    BattleMatchId, BattleRoyaleMatch, MAX_PLAYERS_PER_MATCH, MatchError, TICK_HZ, arena,
};
use battle_royale_protocol::{
    PROTOCOL_VERSION, SheetRevisions, ZONE_PROTOCOL_ID, decode_command, encode_canonical_snapshot,
    encode_snapshot,
};
use game_server::{
    GameSimulation, HostError, MatchHost, MatchId, MatchIdError, MatchRuntime, SimulationError,
    SimulationSnapshot, SnapshotScope,
};
use std::collections::BTreeMap;

pub mod invite;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MatchHostBuildError {
    Empty,
    DuplicateMatch(BattleMatchId),
    MatchId(MatchIdError),
    Host(HostError),
}

impl std::fmt::Display for MatchHostBuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("match host must contain at least one match"),
            Self::DuplicateMatch(match_id) => {
                write!(
                    formatter,
                    "match {} is configured more than once",
                    match_id.get()
                )
            }
            Self::MatchId(error) => error.fmt(formatter),
            Self::Host(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for MatchHostBuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::MatchId(error) => Some(error),
            Self::Host(error) => Some(error),
            Self::Empty | Self::DuplicateMatch(_) => None,
        }
    }
}

pub struct BattleRoyaleGameServerAdapter {
    simulation: BattleRoyaleMatch,
    /// The zone sheet revisions each client last acknowledged on an applied command
    /// (mmorpg #544), so a projection carries a sheet only while that client lacks it.
    /// Projection-only: recovery rebuilds it by replay or starts empty, which resends.
    sheet_acks: BTreeMap<game_server::PlayerId, SheetRevisions>,
}

impl BattleRoyaleGameServerAdapter {
    #[must_use]
    pub fn new(match_id: BattleMatchId) -> Self {
        Self::hosting(HostedMatch::from(match_id))
    }

    /// Hosts a configured match: its id and its per-match netcode option (mmorpg #680).
    #[must_use]
    pub fn hosting(hosted: HostedMatch) -> Self {
        Self::from_simulation(BattleRoyaleMatch::with_hit_rewind(
            hosted.match_id,
            hosted.hit_rewind,
        ))
    }

    /// Hosts an existing match, such as one restored from a canonical snapshot. Sheet
    /// acknowledgements start empty, as after recovery, so the next projections resend.
    #[must_use]
    pub fn from_simulation(simulation: BattleRoyaleMatch) -> Self {
        Self {
            simulation,
            sheet_acks: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn simulation(&self) -> &BattleRoyaleMatch {
        &self.simulation
    }

    pub fn simulation_mut(&mut self) -> &mut BattleRoyaleMatch {
        &mut self.simulation
    }

    #[must_use]
    pub fn into_simulation(self) -> BattleRoyaleMatch {
        self.simulation
    }
}

/// What a browser client must share with this host build to play its matches (#67): the
/// Battle Royale envelope version, the locked MMORPG codec's `PROTOCOL_ID` and the arena
/// content revision of each per-match option. All are read from the compiled crates, never
/// recomputed. A matching envelope version alone says nothing about the inner codec.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WireIdentity {
    pub mode_protocol: u16,
    pub zone_protocol_id: u32,
    pub arena_content_revision: u64,
    pub rewind_arena_content_revision: u64,
}

impl WireIdentity {
    /// The identity this build serves.
    pub fn of_this_build() -> Result<Self, MatchError> {
        Ok(Self {
            mode_protocol: PROTOCOL_VERSION,
            zone_protocol_id: ZONE_PROTOCOL_ID,
            arena_content_revision: arena::content_for(false)?.revision(),
            rewind_arena_content_revision: arena::content_for(true)?.revision(),
        })
    }

    /// One JSON object for launchers and smokes to compare with the client build. Content
    /// revisions are decimal strings, so JavaScript reads them without losing precision.
    #[must_use]
    pub fn to_json(&self) -> String {
        format!(
            "{{\"modeProtocol\":{},\"zoneProtocolId\":{},\"arenaContentRevision\":\"{}\",\"rewindArenaContentRevision\":\"{}\"}}",
            self.mode_protocol,
            self.zone_protocol_id,
            self.arena_content_revision,
            self.rewind_arena_content_revision
        )
    }
}

pub fn route_match_id(match_id: BattleMatchId) -> Result<MatchId, MatchIdError> {
    MatchId::new(format!("br-{:016x}", match_id.get()))
}

/// One match a host serves and its per-match netcode option (mmorpg #680): with
/// `hit_rewind`, the arena trial's capped server rewind of attack-against-body hits, the same
/// for everyone in the match. A bare match id runs without it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostedMatch {
    pub match_id: BattleMatchId,
    pub hit_rewind: bool,
}

impl From<BattleMatchId> for HostedMatch {
    fn from(match_id: BattleMatchId) -> Self {
        Self {
            match_id,
            hit_rewind: false,
        }
    }
}

pub fn build_match_entries<I>(
    matches: I,
) -> Result<Vec<(MatchId, BattleRoyaleGameServerAdapter)>, MatchHostBuildError>
where
    I: IntoIterator,
    I::Item: Into<HostedMatch>,
{
    let matches = matches.into_iter().map(Into::into).collect::<Vec<_>>();
    let match_ids = matches
        .iter()
        .map(|hosted| hosted.match_id)
        .collect::<Vec<_>>();
    validate_match_ids(&match_ids)?;

    matches
        .into_iter()
        .map(|hosted| {
            let route = route_match_id(hosted.match_id).map_err(MatchHostBuildError::MatchId)?;
            Ok((route, BattleRoyaleGameServerAdapter::hosting(hosted)))
        })
        .collect()
}

pub fn build_match_host<I>(
    matches: I,
    reconnect_grace_ticks: u64,
) -> Result<MatchHost<BattleRoyaleGameServerAdapter>, MatchHostBuildError>
where
    I: IntoIterator,
    I::Item: Into<HostedMatch>,
{
    let matches = build_match_entries(matches)?;
    let mut host = MatchHost::new(matches.len()).map_err(MatchHostBuildError::Host)?;
    for (route, simulation) in matches {
        let runtime = MatchRuntime::new(simulation, reconnect_grace_ticks);
        host.insert(route, runtime).map_err(|failure| {
            let (error, _, _) = failure.into_parts();
            MatchHostBuildError::Host(error)
        })?;
    }
    Ok(host)
}

fn validate_match_ids(match_ids: &[BattleMatchId]) -> Result<(), MatchHostBuildError> {
    if match_ids.is_empty() {
        return Err(MatchHostBuildError::Empty);
    }

    let mut ordered = match_ids.to_vec();
    ordered.sort_unstable();
    if let Some(duplicate) = ordered.windows(2).find_map(|pair| {
        let [left, right] = pair else {
            return None;
        };
        (left == right).then_some(*left)
    }) {
        return Err(MatchHostBuildError::DuplicateMatch(duplicate));
    }
    Ok(())
}

impl GameSimulation for BattleRoyaleGameServerAdapter {
    fn tick_hz(&self) -> u16 {
        TICK_HZ
    }

    fn max_players(&self) -> usize {
        MAX_PLAYERS_PER_MATCH
    }

    fn current_tick(&self) -> u64 {
        self.simulation.current_tick()
    }

    fn add_player(&mut self, player_id: game_server::PlayerId) -> Result<(), SimulationError> {
        self.simulation
            .add_player(player_id)
            .map_err(map_match_error)
    }

    fn remove_player(&mut self, player_id: game_server::PlayerId) -> bool {
        self.sheet_acks.remove(&player_id);
        self.simulation.remove_player(player_id)
    }

    fn apply_command(
        &mut self,
        player_id: game_server::PlayerId,
        sequence: u32,
        payload: &[u8],
    ) -> Result<(), SimulationError> {
        let envelope = decode_command(payload).map_err(map_protocol_error)?;
        self.simulation
            .apply_command(player_id, sequence, envelope.command)
            .map_err(map_match_error)?;
        // Only an applied command counts, so replay rebuilds the same acknowledgements.
        if let Some(sheets) = envelope.sheets {
            self.sheet_acks.insert(player_id, sheets);
        }
        Ok(())
    }

    fn advance_tick(&mut self) -> Result<(), SimulationError> {
        self.simulation.advance_tick().map_err(map_match_error)
    }

    fn snapshot_scope(&self) -> SnapshotScope {
        SnapshotScope::PlayerScoped
    }

    fn snapshot(&self) -> Result<SimulationSnapshot, SimulationError> {
        let snapshot = self.simulation.snapshot().map_err(map_match_error)?;
        Ok(SimulationSnapshot::new(
            snapshot.tick,
            encode_canonical_snapshot(&snapshot).map_err(map_protocol_error)?,
        ))
    }

    fn snapshot_for(
        &self,
        player_id: game_server::PlayerId,
    ) -> Result<SimulationSnapshot, SimulationError> {
        let snapshot = self
            .simulation
            .snapshot_for_player(player_id)
            .map_err(map_match_error)?;
        let acknowledged = self.sheet_acks.get(&player_id).copied().unwrap_or_default();
        Ok(SimulationSnapshot::new(
            snapshot.tick,
            encode_snapshot(&snapshot, acknowledged).map_err(map_protocol_error)?,
        ))
    }
}

fn map_match_error(error: battle_royale_core::MatchError) -> SimulationError {
    SimulationError::new(error.to_string())
}

fn map_protocol_error(error: battle_royale_protocol::ProtocolError) -> SimulationError {
    SimulationError::new(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use battle_royale_core::{
        DROP_DURATION_TICKS, LOBBY_COUNTDOWN_TICKS, MatchCommand, MatchPhase,
    };
    use battle_royale_protocol::{decode_canonical_snapshot, decode_snapshot, encode_command};
    use game_server::{RECONNECT_TOKEN_BYTES, ReconnectToken};

    fn token(value: u8) -> ReconnectToken {
        ReconnectToken([value; RECONNECT_TOKEN_BYTES])
    }

    #[test]
    fn route_ids_are_stable_and_url_safe() {
        assert_eq!(
            route_match_id(BattleMatchId::new(0x2a)).unwrap().as_str(),
            "br-000000000000002a"
        );
    }

    #[test]
    fn adapter_keeps_canonical_and_player_snapshots_separate() {
        let mut adapter = BattleRoyaleGameServerAdapter::new(BattleMatchId::new(7));
        adapter.add_player(1).unwrap();
        adapter.add_player(2).unwrap();
        let payload = encode_command(MatchCommand::SetMovement { x: 1, z: 0 });
        adapter.apply_command(1, 9, &payload).unwrap();

        let canonical = decode_canonical_snapshot(&adapter.snapshot().unwrap().payload).unwrap();
        let visible = decode_snapshot(&adapter.snapshot_for(1).unwrap().payload).unwrap();

        assert_eq!(adapter.snapshot_scope(), SnapshotScope::PlayerScoped);
        assert_eq!(canonical.players.len(), 2);
        assert_eq!(canonical.players[0].last_sequence, 9);
        assert_eq!(visible.acknowledged_sequence, 9);
        assert_eq!(visible.players.len(), 2);
    }

    #[test]
    fn adapter_records_sheet_acknowledgements_from_applied_commands() {
        let mut adapter = BattleRoyaleGameServerAdapter::new(BattleMatchId::new(8));
        adapter.add_player(1).unwrap();
        adapter.add_player(2).unwrap();
        // mmorpg-protocol keeps the revisions opaque: take the ones player 1 holds after
        // decoding its first projection.
        let sheets = {
            let mut simulation = BattleRoyaleMatch::new(BattleMatchId::new(8));
            simulation.add_player(1).unwrap();
            simulation.add_player(2).unwrap();
            let visible = simulation.snapshot_for_player(1).unwrap();
            let mut decoder = mmorpg_protocol::SnapshotDecoder::new();
            decoder
                .decode(
                    &mmorpg_protocol::pack_snapshot(&visible.zone)
                        .unwrap()
                        .payload,
                )
                .unwrap();
            decoder.revisions()
        };
        assert_ne!(sheets, SheetRevisions::default());
        let jump = battle_royale_core::ZoneCommand::Jump;
        adapter
            .apply_command(
                1,
                1,
                &battle_royale_protocol::encode_acknowledged_command(sheets, jump),
            )
            .unwrap();
        assert_eq!(adapter.sheet_acks.get(&1), Some(&sheets));
        // A command without an acknowledgement keeps the last one.
        let payload = encode_command(MatchCommand::SetMovement { x: 1, z: 0 });
        adapter.apply_command(1, 2, &payload).unwrap();
        assert_eq!(adapter.sheet_acks.get(&1), Some(&sheets));
        assert!(adapter.remove_player(1));
        assert_eq!(adapter.sheet_acks.get(&1), None);
    }

    #[test]
    fn shared_runtime_drives_match_authority_and_recovery() {
        let match_id = BattleMatchId::new(9);
        let old_token = token(7);
        let replacement_token = token(8);
        let mut runtime = MatchRuntime::new_with_replay_capture(
            BattleRoyaleGameServerAdapter::new(match_id),
            300,
        );
        let first = runtime.admit(old_token).unwrap();
        runtime.admit(token(2)).unwrap();

        let payload = encode_command(MatchCommand::SetMovement { x: 1, z: 0 });
        runtime
            .submit_command(first.player_id, first.connection_epoch, 5, &payload)
            .unwrap();

        for _ in 0..(LOBBY_COUNTDOWN_TICKS + DROP_DURATION_TICKS + 5) {
            runtime.advance_tick().unwrap();
        }
        assert!(runtime.disconnect(first.player_id, first.connection_epoch));

        runtime.freeze_for_recovery();
        let image = runtime.recovery_image().unwrap();
        let mut restored = MatchRuntime::restore_from_recovery(
            BattleRoyaleGameServerAdapter::new(match_id),
            image,
        )
        .unwrap();

        let canonical = decode_canonical_snapshot(&restored.snapshot().unwrap().payload).unwrap();
        let reconnected = restored.reconnect(old_token, replacement_token).unwrap();

        assert_eq!(canonical.phase, MatchPhase::Combat);
        assert_eq!(canonical.players[0].last_sequence, 5);
        assert!(
            canonical.zone.players[0].position[0]
                > battle_royale_core::arena::spawn_grid().origin[0] as f32
        );
        assert_eq!(reconnected.player_id, first.player_id);
        assert_eq!(reconnected.connection_epoch, first.connection_epoch + 1);
    }

    #[test]
    fn host_rejects_empty_and_duplicate_sets_and_keeps_matches_isolated() {
        assert!(matches!(
            build_match_entries([] as [BattleMatchId; 0]),
            Err(MatchHostBuildError::Empty)
        ));
        assert!(matches!(
            build_match_host([] as [BattleMatchId; 0], 120),
            Err(MatchHostBuildError::Empty)
        ));
        assert_eq!(
            build_match_host([BattleMatchId::new(4), BattleMatchId::new(4)], 120).err(),
            Some(MatchHostBuildError::DuplicateMatch(BattleMatchId::new(4)))
        );

        let first = BattleMatchId::new(10);
        let second = BattleMatchId::new(11);
        let entries = build_match_entries([first, second]).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, route_match_id(first).unwrap());
        assert_eq!(entries[1].0, route_match_id(second).unwrap());
        let first_route = route_match_id(first).unwrap();
        let second_route = route_match_id(second).unwrap();
        let mut host = build_match_host([first, second], 120).unwrap();

        host.with_runtime_mut(&first_route, |runtime| runtime.advance_tick())
            .unwrap()
            .unwrap();

        assert_eq!(host.runtime(&first_route).unwrap().current_tick(), 1);
        assert_eq!(host.runtime(&second_route).unwrap().current_tick(), 0);
    }
}
