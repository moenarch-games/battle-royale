use battle_royale_core::*;
use mmorpg_core::{PlayerClass, Sex};
fn start(simulation: &mut BattleRoyaleMatch) {
    simulation.add_player(1).unwrap();
    simulation.add_player(2).unwrap();
    for _ in 0..LOBBY_COUNTDOWN_TICKS {
        simulation.advance_tick().unwrap();
    }
    assert_eq!(simulation.phase(), MatchPhase::Drop);
    assert!(simulation.add_player(3).is_err());
    for _ in 0..DROP_DURATION_TICKS {
        simulation.advance_tick().unwrap();
    }
    assert_eq!(simulation.phase(), MatchPhase::Combat);
}
#[test]
fn lobby_selection_movement_and_phase_lock_share_real_character_state() {
    let mut simulation = BattleRoyaleMatch::new(BattleMatchId::new(7));
    simulation.add_player(1).unwrap();
    for _ in 0..LOBBY_COUNTDOWN_TICKS + 5 {
        simulation.advance_tick().unwrap();
    }
    assert_eq!(simulation.phase(), MatchPhase::Waiting);
    let build = EphemeralCharacterBuild::standard(ClassChoice {
        class: PlayerClass::Arcanist,
        sex: Sex::Female,
    })
    .unwrap();
    simulation
        .apply_command(1, 1, MatchCommand::SelectBuild(build))
        .unwrap();
    let view = simulation.snapshot_for_player(1).unwrap();
    assert_eq!(view.zone.viewer.class, Some(build.class()));
    assert_eq!(view.zone.viewer.level, mmorpg_core::MAX_PLAYER_LEVEL);
    simulation
        .apply_command(1, 2, MatchCommand::SetMovement { x: 1, z: 0 })
        .unwrap();
    simulation.advance_tick().unwrap();
    let before = simulation.snapshot().unwrap();
    assert!(before.zone.players[0].position[0] > arena::spawn_grid().origin[0] as f32);
    assert!(
        simulation
            .apply_command(1, 2, MatchCommand::SetMovement { x: 0, z: 1 })
            .is_err()
    );
    assert_eq!(simulation.snapshot().unwrap(), before);
    simulation.add_player(2).unwrap();
    for _ in 0..LOBBY_COUNTDOWN_TICKS {
        simulation.advance_tick().unwrap();
    }
    assert_eq!(simulation.phase(), MatchPhase::Drop);
    let before = simulation.snapshot().unwrap();
    for command in [
        MatchCommand::SelectBuild(build),
        MatchCommand::Character(ZoneCommand::ChooseClass { class: 0, sex: 0 }),
        MatchCommand::Character(ZoneCommand::UnequipItem { equipment_slot: 0 }),
        MatchCommand::Character(ZoneCommand::ReleaseSpirit),
    ] {
        assert!(simulation.apply_command(1, 3, command).is_err());
        assert_eq!(simulation.snapshot().unwrap(), before);
    }
    let view = simulation.snapshot_for_player(1).unwrap();
    assert_eq!(view.acknowledged_sequence, 2);
    assert_eq!(view.players.len(), 2);
}
#[test]
fn the_storm_reaches_no_spawn_slot_in_the_first_two_minutes_of_combat() {
    let grid = arena::spawn_grid();
    let columns = i32::from(grid.columns);
    let grace = 120 * u64::from(TICK_HZ);
    for match_id in 0..256 {
        let storm = BattleRoyaleMatch::storm_after(BattleMatchId::new(match_id), grace);
        for slot in 0..512_i32 {
            let x = grid.origin[0] + slot % columns * grid.spacing;
            let z = grid.origin[1] + slot / columns * grid.spacing;
            let dx = i64::from(x - storm.center[0]);
            let dz = i64::from(z - storm.center[1]);
            assert!(
                dx * dx + dz * dz < i64::from(storm.radius).pow(2),
                "match {match_id} slot {slot} is in the storm"
            );
        }
    }
}
#[test]
fn retirement_storm_and_finished_state_preserve_existing_mode_rules() {
    let mut lobby = BattleRoyaleMatch::new(BattleMatchId::new(13));
    lobby.add_player(1).unwrap();
    assert!(lobby.remove_player(1));
    assert_eq!(lobby.player_count(), 0);
    assert!(lobby.snapshot().unwrap().zone.players.is_empty());
    let mut active = BattleRoyaleMatch::new(BattleMatchId::new(14));
    start(&mut active);
    let before = active.storm_snapshot();
    for _ in 0..STORM_DELAY_TICKS + 1 {
        active.advance_tick().unwrap();
    }
    let shrinking = active.storm_snapshot();
    assert_eq!(before.radius, INITIAL_STORM_RADIUS_UNITS);
    assert!(shrinking.damage_active && shrinking.radius < before.radius);
    assert_eq!(before.center, shrinking.center);
    assert!(active.remove_player(1));
    assert_eq!(active.phase(), MatchPhase::Finished);
    assert_eq!(active.winner(), Some(2));
    let finished = active.snapshot().unwrap();
    assert_eq!(
        finished.players[0].elimination_cause,
        Some(EliminationCause::SessionExpired)
    );
    assert_eq!(finished.zone.players.len(), 1);
    BattleRoyaleMatch::from_snapshot(finished.clone()).unwrap();
    assert!(active.remove_player(2));
    assert_eq!(active.snapshot().unwrap(), finished);
    active.advance_tick().unwrap();
    let later = active.snapshot().unwrap();
    assert_eq!(later.zone, finished.zone);
    assert!(
        active
            .apply_command(2, 1, MatchCommand::SetMovement { x: 1, z: 0 })
            .is_err()
    );
}

#[test]
fn actual_storm_damage_and_elimination_continue_through_a_complete_checkpoint() {
    let mut simulation = BattleRoyaleMatch::new(BattleMatchId::new(11));
    start(&mut simulation);
    let initial = simulation.snapshot().unwrap().zone.players[0].combat.health;
    let mut damaged = false;
    for _ in 0..STORM_DELAY_TICKS {
        simulation.advance_tick().unwrap();
    }
    for _ in 0..STORM_SHRINK_DURATION_TICKS {
        simulation.advance_tick().unwrap();
        let state = simulation.snapshot().unwrap();
        damaged |= state.zone.players.iter().any(|p| p.combat.health < initial);
        if damaged {
            let mut restored = BattleRoyaleMatch::from_snapshot(state).unwrap();
            for _ in 0..300 {
                simulation.advance_tick().unwrap();
                restored.advance_tick().unwrap();
                let expected = simulation.snapshot().unwrap();
                assert_eq!(expected, restored.snapshot().unwrap());
                if simulation.phase() == MatchPhase::Finished {
                    assert!(
                        expected
                            .players
                            .iter()
                            .any(|p| p.elimination_cause == Some(EliminationCause::Storm))
                    );
                    assert!(expected.zone.players.iter().any(|p| p.combat.health == 0));
                    return;
                }
            }
            panic!("ongoing storm must eliminate a character");
        }
    }
    panic!("shrinking storm must apply real shared-zone damage");
}
#[test]
fn hit_rewind_is_a_per_match_option_that_recovery_keeps() {
    let plain = BattleRoyaleMatch::new(BattleMatchId::new(7));
    let mut rewound = BattleRoyaleMatch::with_hit_rewind(BattleMatchId::new(8), true);
    assert!(!plain.hit_rewind());
    assert!(rewound.hit_rewind());
    assert_ne!(
        arena::content_for(true).unwrap().revision(),
        arena::content().unwrap().revision()
    );
    start(&mut rewound);
    let restored = BattleRoyaleMatch::from_snapshot(rewound.snapshot().unwrap()).unwrap();
    assert!(restored.hit_rewind());
    assert_eq!(restored.snapshot().unwrap(), rewound.snapshot().unwrap());
}

#[test]
fn drawing_a_weapon_is_not_an_attack_or_a_loadout_change() {
    let mut game = BattleRoyaleMatch::new(BattleMatchId::new(1));
    game.add_player(1).unwrap();
    game.add_player(2).unwrap();
    let toggle = |drawn| MatchCommand::Character(ZoneCommand::SetWeaponDrawn(drawn));
    let swing = MatchCommand::Character(ZoneCommand::Swing {
        facing: 0,
        aim: None,
    });
    for _ in 0..LOBBY_COUNTDOWN_TICKS {
        game.advance_tick().unwrap();
    }
    assert_eq!(game.phase(), MatchPhase::Drop);
    game.apply_command(1, 1, toggle(true)).unwrap();
    game.advance_tick().unwrap();
    assert!(
        game.snapshot_for_player(1)
            .unwrap()
            .zone
            .viewer
            .weapon_drawn
    );
    let drawn = game.snapshot().unwrap();
    assert!(game.apply_command(1, 2, swing).is_err());
    assert!(game.apply_command(1, 1, toggle(false)).is_err());
    assert!(
        game.apply_command(
            1,
            2,
            MatchCommand::Character(ZoneCommand::UnequipItem { equipment_slot: 0 })
        )
        .is_err()
    );
    assert_eq!(game.snapshot().unwrap(), drawn);
    let mut restored = BattleRoyaleMatch::from_snapshot(drawn).unwrap();
    for _ in 0..DROP_DURATION_TICKS {
        restored.advance_tick().unwrap();
    }
    assert_eq!(restored.phase(), MatchPhase::Combat);
    assert!(
        restored
            .snapshot_for_player(1)
            .unwrap()
            .zone
            .viewer
            .weapon_drawn
    );
    restored.apply_command(1, 2, toggle(false)).unwrap();
    restored.advance_tick().unwrap();
    let view = restored.snapshot_for_player(1).unwrap();
    assert!(!view.zone.viewer.weapon_drawn);
    assert_eq!(view.acknowledged_sequence, 2);
    restored.remove_player(2);
    assert_eq!(restored.phase(), MatchPhase::Finished);
    assert!(restored.apply_command(1, 3, toggle(true)).is_err());
}
