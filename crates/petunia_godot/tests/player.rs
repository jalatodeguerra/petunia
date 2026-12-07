mod common;
use common::demo;
use petunia_godot::player::Player;

fn player() -> Player {
    Player::from_json(&demo::export(&demo::build()).json).unwrap()
}

#[test]
fn lists_animations() {
    let mut names = player().animation_names();
    names.sort();
    assert_eq!(names, ["idle", "walk"]);
}

#[test]
fn unknown_animation_is_rejected() {
    let mut p = player();
    assert!(!p.play("nope"));
    assert!(!p.is_playing());
}

#[test]
fn looping_walk_fires_footsteps_every_cycle() {
    let mut p = player();
    p.set_looping(true);
    assert!(p.play("walk"));
    let mut events = Vec::new();
    for _ in 0..200 {
        // 2 s at 100 fps: 2.5 cycles.
        let o = p.advance(0.01);
        assert!(o.finished.is_none());
        events.extend(o.events);
    }
    let seq: Vec<(i32, &str)> = events.iter().map(|e| (e.int, e.string.as_str())).collect();
    // t = 0.2, 0.6, 1.0, 1.4, 1.8 (the 2.0 s sample ends just short of the next one).
    assert_eq!(
        seq,
        [
            (0, "left"),
            (1, "right"),
            (0, "left"),
            (1, "right"),
            (0, "left")
        ]
    );
    assert_eq!(events[0].name, "footstep");
    assert_eq!(events[0].float, 0.5);
}

#[test]
fn non_looping_finishes_once_and_holds_the_last_pose() {
    let mut p = player();
    p.set_looping(false);
    p.play("walk");
    let mut finished = 0;
    for _ in 0..200 {
        let o = p.advance(0.01);
        if let Some(n) = o.finished {
            assert_eq!(n, "walk");
            finished += 1;
        }
    }
    assert_eq!(finished, 1);
    assert!(!p.is_playing());
    assert!((p.time() - 0.8).abs() < 1e-9);
}

#[test]
fn speed_scales_time_and_negative_plays_backwards() {
    let mut p = player();
    p.speed = 2.0;
    p.play("walk");
    p.advance(0.0);
    p.advance(0.1);
    assert!((p.time() - 0.2).abs() < 1e-9);
    let mut p = player();
    p.speed = -1.0;
    p.set_looping(false);
    p.play("walk");
    assert!((p.time() - 0.8).abs() < 1e-9);
    p.advance(0.0);
    p.advance(0.3);
    assert!((p.time() - 0.5).abs() < 1e-9);
}

#[test]
fn seek_wraps_and_fires_nothing() {
    let mut p = player();
    p.play("walk");
    p.seek(1.0);
    assert!((p.time() - 0.2).abs() < 1e-9);
    let o = p.advance(0.0);
    assert!(o.events.is_empty());
}

#[test]
fn stop_returns_to_the_setup_pose() {
    let mut p = player();
    p.play("walk");
    p.seek(0.3);
    let moved = p.pose.world.clone();
    p.stop();
    assert!(!p.is_playing());
    assert_ne!(p.pose.world, moved);
    assert_eq!(p.advance(0.1), Default::default());
}

#[test]
fn blink_cel_switches() {
    let mut p = player();
    p.play("walk");
    let face = p.rig.slot_index("face").unwrap() as usize;
    p.seek(0.1);
    assert_eq!(p.pose.cels[face], 0);
    p.seek(0.65);
    assert_eq!(p.pose.cels[face], 1);
}

#[test]
fn bad_json_reports_an_error() {
    assert!(Player::from_json("{").is_err());
    assert!(Player::from_json("{\"format_version\":[9,0]}").is_err());
}
