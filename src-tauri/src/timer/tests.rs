use super::*;

pub fn task() -> Task {
    Task {
        task_id: "task".into(),
        title: "Original".into(),
        status: "open".into(),
        target_ms: 120_000,
        description: String::new(),
        expected_outcome: "Result".into(),
        time_zone: "Asia/Shanghai".into(),
        planned_start_utc: None,
        planned_end_utc: None,
        all_day_start_date: None,
        all_day_end_date: None,
        local_revision: 1,
        deleted_at: None,
        source_kind: "local".into(),
        account_id: None,
        managed: false,
    }
}

fn start(engine: &mut TimerEngine, mono: u64, utc: i64, duration: i64) {
    engine
        .apply(
            &TimerAction::Start {
                task_id: "task".into(),
                focus_ms: duration,
                short_break_ms: 5000,
                long_break_ms: 10000,
            },
            Some(task()),
            mono,
            utc,
        )
        .unwrap();
}

#[test]
fn pauses_are_excluded_and_completion_caps_exactly_at_target() {
    let mut engine = TimerEngine::new(Default::default(), 0, 1_000_000);
    start(&mut engine, 0, 1_000_000, 10000);
    engine.tick(5000, 1_005_000);
    engine
        .apply(
            &TimerAction::Pause {
                reason_code: None,
                reason_text: None,
            },
            None,
            5000,
            1_005_000,
        )
        .unwrap();
    engine.tick(12000, 1_012_000);
    assert_eq!(engine.snapshot.session.as_ref().unwrap().active_ms, 5000);
    engine
        .apply(&TimerAction::Resume, None, 12000, 1_012_000)
        .unwrap();
    assert_eq!(engine.tick(20000, 1_020_000), Some("session_ended"));
    let session = engine.snapshot.session.as_ref().unwrap();
    assert_eq!(session.active_ms, 10000);
    assert_eq!(session.segments.len(), 2);
    assert_eq!(
        session.segments.iter().map(|s| s.active_ms).sum::<i64>(),
        10000
    );
    assert_eq!(session.ended_at, Some(1_017_000));
    assert_eq!(session.task.status, "open");
    assert_eq!(engine.snapshot.completed_cycles, 1);
    assert_eq!(engine.tick(21000, 1_021_000), None);
}

#[test]
fn early_end_and_cancel_are_distinct_from_completed_cycles() {
    for (action, reason, state) in [
        (TimerAction::Finish, "early_end", "finished"),
        (TimerAction::Cancel, "cancelled", "cancelled"),
    ] {
        let mut engine = TimerEngine::new(Default::default(), 0, 0);
        start(&mut engine, 0, 0, 10000);
        engine.tick(1000, 1000);
        engine.apply(&action, None, 1000, 1000).unwrap();
        assert_eq!(engine.snapshot.completed_cycles, 0);
        assert_eq!(
            engine
                .snapshot
                .session
                .as_ref()
                .unwrap()
                .end_reason
                .as_deref(),
            Some(reason)
        );
        assert_eq!(engine.snapshot.state, state);
    }
}

#[test]
fn breaks_are_manual_and_fourth_completed_cycle_uses_long_break() {
    let mut engine = TimerEngine::new(Default::default(), 0, 0);
    for cycle in 1..=4 {
        let mono = (cycle - 1) * 1000;
        start(&mut engine, mono, mono as i64, 1000);
        engine.tick(mono + 1000, (mono + 1000) as i64);
        assert_eq!(engine.snapshot.state, "finished");
        engine
            .apply(
                &TimerAction::StartBreak,
                None,
                mono + 1000,
                (mono + 1000) as i64,
            )
            .unwrap();
        assert_eq!(
            engine.snapshot.rest_remaining_ms,
            if cycle == 4 { 10000 } else { 5000 }
        );
        assert_eq!(engine.snapshot.session.as_ref().unwrap().active_ms, 1000);
        engine
            .apply(
                &TimerAction::SkipBreak,
                None,
                mono + 1000,
                (mono + 1000) as i64,
            )
            .unwrap();
        assert_eq!(engine.snapshot.state, "idle");
    }
}

#[test]
fn long_gap_or_clock_jump_requires_recovery_without_credit() {
    for (mono, utc) in [(20000, 20000), (1000, 100000), (1000, -100000)] {
        let mut engine = TimerEngine::new(Default::default(), 0, 0);
        start(&mut engine, 0, 0, 30000);
        assert_eq!(engine.tick(mono, utc), Some("recovery_required"));
        assert_eq!(engine.snapshot.session.as_ref().unwrap().active_ms, 0);
        assert_eq!(engine.snapshot.state, "recovery_required");
    }
}

#[test]
fn invalid_transitions_and_durations_do_not_start_sessions() {
    let mut engine = TimerEngine::new(Default::default(), 0, 0);
    assert!(engine.apply(&TimerAction::Resume, None, 0, 0).is_err());
    assert!(engine
        .apply(
            &TimerAction::Start {
                task_id: "task".into(),
                focus_ms: 0,
                short_break_ms: 1,
                long_break_ms: 1
            },
            Some(task()),
            0,
            0
        )
        .is_err());
    assert!(engine.snapshot.session.is_none());
    start(&mut engine, 0, 0, 10000);
    assert!(engine
        .apply(
            &TimerAction::Start {
                task_id: "task".into(),
                focus_ms: 1,
                short_break_ms: 1,
                long_break_ms: 1
            },
            Some(task()),
            0,
            0
        )
        .is_err());
}

#[test]
fn recovery_corrections_are_bounded_explicit_and_not_repeatable() {
    let mut engine = TimerEngine::new(Default::default(), 0, 0);
    start(&mut engine, 0, 0, 10000);
    engine.tick(1000, 1000);
    engine.recover_at("restart", 10000);
    assert_eq!(
        engine.snapshot.recovery.as_ref().unwrap().max_credit_ms,
        5000
    );
    assert!(engine
        .apply(&TimerAction::Resume, None, 10000, 10000)
        .is_err());
    assert!(engine
        .apply(
            &TimerAction::ResolveRecovery {
                add_ms: 5001,
                continue_focus: true
            },
            None,
            10000,
            10000
        )
        .is_err());
    assert!(engine
        .apply(
            &TimerAction::ResolveRecovery {
                add_ms: -1,
                continue_focus: true
            },
            None,
            10000,
            10000
        )
        .is_err());
    assert_eq!(
        engine
            .apply(
                &TimerAction::ResolveRecovery {
                    add_ms: 2000,
                    continue_focus: false
                },
                None,
                10000,
                10000
            )
            .unwrap(),
        "duration_corrected"
    );
    assert_eq!(engine.snapshot.state, "paused");
    assert_eq!(engine.snapshot.session.as_ref().unwrap().active_ms, 3000);
    assert_eq!(
        engine
            .snapshot
            .session
            .as_ref()
            .unwrap()
            .segments
            .last()
            .unwrap()
            .recovery_reason
            .as_deref(),
        Some("user_confirmed")
    );
    assert!(engine
        .apply(
            &TimerAction::ResolveRecovery {
                add_ms: 2000,
                continue_focus: false
            },
            None,
            10000,
            10000
        )
        .is_err());
}

#[test]
fn known_sleep_cannot_be_credited_and_recovery_can_reach_target_once() {
    let mut engine = TimerEngine::new(Default::default(), 0, 0);
    start(&mut engine, 0, 0, 2000);
    engine.tick(1000, 1000);
    engine.recover_at("suspend", 2000);
    assert_eq!(engine.snapshot.recovery.as_ref().unwrap().max_credit_ms, 0);
    assert!(engine
        .apply(
            &TimerAction::ResolveRecovery {
                add_ms: 1,
                continue_focus: true
            },
            None,
            2000,
            2000
        )
        .is_err());
    engine
        .apply(
            &TimerAction::ResolveRecovery {
                add_ms: 0,
                continue_focus: true,
            },
            None,
            2000,
            2000,
        )
        .unwrap();
    engine.tick(2500, 2500);
    engine.recover_at("restart", 5000);
    assert_eq!(
        engine.snapshot.recovery.as_ref().unwrap().max_credit_ms,
        500
    );
    engine
        .apply(
            &TimerAction::ResolveRecovery {
                add_ms: 500,
                continue_focus: true,
            },
            None,
            5000,
            5000,
        )
        .unwrap();
    assert_eq!(engine.snapshot.state, "finished");
    assert_eq!(engine.snapshot.completed_cycles, 1);
}
