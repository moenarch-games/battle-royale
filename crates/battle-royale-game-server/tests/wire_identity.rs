//! The Battle Royale envelope version does not vouch for the embedded MMORPG codec (#67): a
//! client and host that agree on mode protocol 3 but were built from different MMORPG
//! codecs must still fail closed, and the host reports the identity a client must share.
use battle_royale_core::{BattleRoyaleMatch, MatchCommand, ZoneCommand, arena};
use battle_royale_game_server::WireIdentity;
use battle_royale_protocol::{
    PROTOCOL_VERSION, SheetRevisions, ZONE_PROTOCOL_ID, decode_command, decode_snapshot,
    encode_command, encode_snapshot,
};

/// Another codec's 24-bit ID: the same bytes with the leading one changed.
fn other_id_bytes() -> [u8; 3] {
    let [_, high, middle, low] = ZONE_PROTOCOL_ID.to_be_bytes();
    [high ^ 0x5a, middle, low]
}

#[test]
fn the_host_reports_the_compiled_identities() {
    let identity = WireIdentity::of_this_build().unwrap();
    assert_eq!(identity.mode_protocol, PROTOCOL_VERSION);
    assert_eq!(identity.zone_protocol_id, ZONE_PROTOCOL_ID);
    assert_eq!(
        identity.arena_content_revision,
        arena::content_for(false).unwrap().revision()
    );
    assert_ne!(
        identity.arena_content_revision,
        identity.rewind_arena_content_revision
    );
    assert_eq!(
        identity.to_json(),
        format!(
            "{{\"modeProtocol\":{PROTOCOL_VERSION},\"zoneProtocolId\":{ZONE_PROTOCOL_ID},\"arenaContentRevision\":\"{}\",\"rewindArenaContentRevision\":\"{}\"}}",
            identity.arena_content_revision, identity.rewind_arena_content_revision
        )
    );
}

#[test]
fn a_snapshot_from_another_inner_codec_fails_closed_under_the_same_mode_protocol() {
    let mut simulation = BattleRoyaleMatch::new(battle_royale_core::BattleMatchId::new(7));
    simulation.add_player(1).unwrap();
    let projection = simulation.snapshot_for_player(1).unwrap();
    let mut bytes = encode_snapshot(&projection, SheetRevisions::default()).unwrap();
    decode_snapshot(&bytes).unwrap();

    // The zone payload closes the projection, after its u32 length.
    let zone_start = (4..bytes.len())
        .find(|&start| {
            let length = u32::from_le_bytes(bytes[start - 4..start].try_into().unwrap());
            length as usize == bytes.len() - start
        })
        .unwrap();
    let [_, high, middle, low] = ZONE_PROTOCOL_ID.to_be_bytes();
    assert_eq!(bytes[zone_start..zone_start + 3], [high, middle, low]);
    assert_eq!(bytes[4..6], PROTOCOL_VERSION.to_le_bytes());
    bytes[zone_start..zone_start + 3].copy_from_slice(&other_id_bytes());

    assert!(decode_snapshot(&bytes).is_err());
}

#[test]
fn a_character_command_from_another_inner_codec_fails_closed_under_the_same_mode_protocol() {
    let command = MatchCommand::Character(ZoneCommand::Move {
        forward: 1,
        strafe: 0,
        facing: 0,
    });
    let mut bytes = encode_command(command);
    assert_eq!(decode_command(&bytes).unwrap().command, command);

    // Mode version u16, kind 3, then the MMORPG command led by the ID's low byte.
    assert_eq!(bytes[..3], [PROTOCOL_VERSION.to_le_bytes()[0], 0, 3]);
    assert_eq!(bytes[3], ZONE_PROTOCOL_ID.to_be_bytes()[3]);
    bytes[3] = other_id_bytes()[2] ^ 0x5a;

    assert!(decode_command(&bytes).is_err());
}
