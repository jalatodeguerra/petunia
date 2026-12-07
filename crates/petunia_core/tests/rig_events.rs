use petunia_core::eval::*;
use petunia_core::math::Transform2D;
use petunia_core::runtime::*;
use petunia_core::time::Ticks;

mod common;
use common::*;

fn clip(duration: i64, looping: bool, events: &[(i64, &str)]) -> CompiledClip {
    CompiledClip {
        name: "c".into(),
        duration: Ticks(duration),
        looping,
        events: events
            .iter()
            .map(|(t, n)| CompiledEvent {
                time: Ticks(*t),
                name: n.to_string(),
                int: 0,
                float_bits: 0,
                string: String::new(),
            })
            .collect(),
        ..Default::default()
    }
}

struct Harness {
    rig: CompiledRig,
    pose: PoseBuffer,
    state: InstanceState,
}

impl Harness {
    fn new() -> Self {
        let rig = mini_rig(&[("root", None, Transform2D::IDENTITY, 1.0)]);
        let pose = PoseBuffer::new(&rig);
        Self {
            rig,
            pose,
            state: InstanceState::new(4),
        }
    }
    /// Evaluate at `ticks` and return the fired event names.
    fn at(&mut self, c: &CompiledClip, ticks: i64) -> Vec<String> {
        let s = [ClipSample::new(c, ticks as f64 / 6000.0)];
        evaluate(&self.rig, &s, &mut self.pose, &mut self.state, 0.0);
        self.pose
            .events
            .iter()
            .map(|e| c.events[e.event as usize].name.clone())
            .collect()
    }
}

#[test]
fn tick_zero_fires_once_per_loop() {
    let c = clip(600, true, &[(0, "a"), (300, "b")]);
    let mut h = Harness::new();
    assert_eq!(h.at(&c, 0), ["a"]);
    assert!(h.at(&c, 0).is_empty(), "same instant: no refire");
    assert!(h.at(&c, 100).is_empty());
    assert_eq!(h.at(&c, 300), ["b"], "inclusive at curr");
    assert!(h.at(&c, 301).is_empty(), "exclusive at prev");
    assert_eq!(
        h.at(&c, 650),
        ["a"],
        "wrap fires tick 0 of the next loop once"
    );
    assert!(h.at(&c, 700).is_empty());
    assert_eq!(h.at(&c, 900), ["b"]);
    assert_eq!(h.at(&c, 1200), ["a"]);
}

#[test]
fn wrapping_interval_is_split() {
    let c = clip(600, true, &[(0, "a"), (500, "late"), (300, "b")]);
    // events must be sorted by time: rebuild sorted
    let mut ev = c.events.clone();
    ev.sort_by_key(|e| e.time);
    let c = CompiledClip { events: ev, ..c };
    let mut h = Harness::new();
    h.at(&c, 400);
    // 400 -> 700 crosses the wrap: "late"(500) then "a"(600).
    assert_eq!(h.at(&c, 700), ["late", "a"]);
}

#[test]
fn several_wraps_in_one_dt() {
    let c = clip(600, true, &[(0, "a"), (300, "b")]);
    let mut h = Harness::new();
    assert_eq!(h.at(&c, 0), ["a"]);
    // (0, 2100]: b@300 a@600 b@900 a@1200 b@1500 a@1800 b@2100
    assert_eq!(h.at(&c, 2100), ["b", "a", "b", "a", "b", "a", "b"]);
}

#[test]
fn reverse_play_mirrors_the_rule() {
    let c = clip(600, true, &[(0, "a"), (300, "b")]);
    let mut h = Harness::new();
    h.state.set_prev_ticks(0, 1500.0);
    // [curr, prev): b@1200+... within [1100, 1500): a@1200, b@1500 is excluded (== prev), b@900 below.
    assert_eq!(h.at(&c, 1100), ["a"]);
    // [800, 1100): b@900
    assert_eq!(h.at(&c, 800), ["b"]);
    // [600, 800): a@600 (inclusive at curr)
    assert_eq!(h.at(&c, 600), ["a"]);
    assert!(h.at(&c, 600).is_empty());
    // Several reverse wraps: [0, 600): a@0 only... plus none at 300? b@300 in [0,600).
    assert_eq!(h.at(&c, 0), ["b", "a"]);
}

#[test]
fn seek_fires_nothing_and_restarts_tracking() {
    let c = clip(600, true, &[(0, "a"), (300, "b")]);
    let mut h = Harness::new();
    h.at(&c, 100);
    let s = [ClipSample::new(&c, 0.0)];
    seek(&h.rig, &s, &mut h.pose, &mut h.state, 300.0 / 6000.0);
    assert!(h.pose.events.is_empty());
    assert!(
        h.at(&c, 300).is_empty(),
        "seek moved prev to 300; nothing new yet"
    );
    assert!(h.at(&c, 400).is_empty());
    assert_eq!(h.at(&c, 600), ["a"]);
    // reset restarts: tick 0 fires again.
    reset(&mut h.state, &mut h.pose, &h.rig);
    assert_eq!(h.at(&c, 0), ["a"]);
}

#[test]
fn non_looping_clamps_at_end() {
    let c = clip(600, false, &[(0, "a"), (600, "end")]);
    let mut h = Harness::new();
    assert_eq!(h.at(&c, 0), ["a"]);
    assert_eq!(h.at(&c, 900), ["end"]);
    assert!(h.at(&c, 1200).is_empty());
    assert!(h.at(&c, 5000).is_empty());
}

#[test]
fn zero_weight_and_overflow_are_safe() {
    let c = clip(60, true, &[(0, "a")]);
    let rig = mini_rig(&[("root", None, Transform2D::IDENTITY, 1.0)]);
    let mut pose = PoseBuffer::with_event_capacity(&rig, 3);
    let mut state = InstanceState::new(1);
    let mut s = [ClipSample::new(&c, 0.0)];
    s[0].weight = 0.0;
    evaluate(&rig, &s, &mut pose, &mut state, 0.0);
    assert!(pose.events.is_empty());
    s[0].weight = 1.0;
    s[0].time = 1000.0; // thousands of loops in one step
    evaluate(&rig, &s, &mut pose, &mut state, 0.0);
    assert_eq!(pose.events.len(), 3);
    assert!(pose.dropped_events > 0);
}

#[test]
fn negative_playhead_fires_in_both_directions() {
    let c = clip(600, true, &[(0, "a"), (450, "b")]);
    let mut h = Harness::new();
    // Reverse across tick 0 into the previous loop: a@0, then b@-150.
    h.state.set_prev_ticks(0, 300.0);
    assert_eq!(h.at(&c, -300), ["a", "b"]);
    // Forward across tick 0 from the previous loop: b@-150, then a@0.
    h.state.set_prev_ticks(0, -300.0);
    assert_eq!(h.at(&c, 300), ["b", "a"]);
    // Entirely negative: a@-600 and b@-150.
    h.state.set_prev_ticks(0, -700.0);
    assert_eq!(h.at(&c, -100), ["a", "b"]);
    h.state.set_prev_ticks(0, -100.0);
    assert_eq!(h.at(&c, -700), ["b", "a"]);
}

#[test]
fn event_at_duration_does_not_fire_at_forward_start() {
    let c = clip(600, true, &[(0, "a"), (600, "z")]);
    let mut h = Harness::new();
    assert_eq!(h.at(&c, 0), ["a"]);
    let mut h = Harness::new();
    assert!(h.at(&c, -300).is_empty(), "start before 0 fires nothing");
    // Now a normal step across tick 0: z of the previous loop and a of this one.
    assert_eq!(h.at(&c, 0), ["z", "a"]);
}

#[test]
fn reverse_start_mirrors_forward_start() {
    for looping in [true, false] {
        let c = clip(600, looping, &[(0, "a"), (300, "b"), (600, "z")]);
        let mut h = Harness::new();
        let s = [ClipSample::new(&c, 600.0 / 6000.0).reversed()];
        evaluate(&h.rig, &s, &mut h.pose, &mut h.state, 0.0);
        let names: Vec<_> = h
            .pose
            .events
            .iter()
            .map(|e| &c.events[e.event as usize].name)
            .collect();
        assert_eq!(names, ["z"], "event at the end fires once at reverse start");
        assert_eq!(h.at(&c, 300), ["b"]);
        if looping {
            // Wrapping backwards: a@0 and z@0 (end of the previous loop) share the instant.
            assert_eq!(h.at(&c, 0), ["a", "z"]);
            assert_eq!(h.at(&c, -300), ["b"]);
        } else {
            assert_eq!(h.at(&c, 0), ["a"]);
            assert!(h.at(&c, -300).is_empty());
        }
    }
}

#[test]
fn dropped_events_counts_only_what_was_dropped() {
    let rig = mini_rig(&[("root", None, Transform2D::IDENTITY, 1.0)]);
    let c = clip(600, true, &[(0, "a"), (300, "b")]);
    let run = |cap: usize, prev: Option<f64>, to_ticks: f64| {
        let mut pose = PoseBuffer::with_event_capacity(&rig, cap);
        let mut st = InstanceState::new(1);
        if let Some(p) = prev {
            st.set_prev_ticks(0, p);
        }
        let s = [ClipSample::new(&c, to_ticks / 6000.0)];
        evaluate(&rig, &s, &mut pose, &mut st, 0.0);
        (pose.events.len(), pose.dropped_events)
    };
    // Exactly fitting: a@0, b@300 -> nothing dropped.
    assert_eq!(run(2, None, 300.0), (2, 0));
    // Fewer events than capacity.
    assert_eq!(run(2, Some(10.0), 500.0), (1, 0));
    // 8 hits at 0..=2100 with room for 3.
    assert_eq!(run(3, None, 2100.0), (3, 5));
    // Thousands of loops: 20001 hits in [0, 6e6], 3 kept.
    assert_eq!(run(3, None, 6_000_000.0), (3, 19_998));
    // Reverse: 20000 hits in [0, 6e6), 3 kept.
    assert_eq!(run(3, Some(6_000_000.0), 0.0), (3, 19_997));
}
