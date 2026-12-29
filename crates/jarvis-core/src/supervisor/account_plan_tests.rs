use super::*;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const NOW: i64 = 1_000 * DAY;

fn view(short: (f64, i64), week: (f64, i64)) -> View {
    View {
        account: None, state: State::Open, age_ms: 0, running: 0, short_cost: None, long_cost: None,
        windows: vec![
            Window { span: Span::Short, left: short.0, reset: Some(NOW + short.1) },
            Window { span: Span::Week, left: week.0, reset: Some(NOW + week.1) },
        ],
    }
}

fn measured(mut v: View, short: f64, week: f64) -> View {
    (v.short_cost, v.long_cost) = (Some(short), Some(week));
    v
}

fn unknown() -> View {
    View { account: None, state: State::Open, age_ms: 0, running: 0, short_cost: None, long_cost: None, windows: vec![] }
}

fn new_turn() -> Ask {
    Ask { current: None, talking: false, chosen: false, manual: false, asked: false, reserve: 0.0 }
}

fn pick(views: &[View], ask: &Ask) -> usize {
    match decide(views, ask) {
        Decision::Use(i, _) => i,
        other => panic!("{other:?}"),
    }
}

#[test]
fn twenty_agents_fill_the_week_that_ends_first_and_then_the_next() {
    // The owner's example: 50 percent left and a reset tomorrow, beside two fuller accounts.
    let mut views = [
        measured(view((100.0, 5 * HOUR), (100.0, 6 * DAY)), 8.0, 2.0),
        measured(view((100.0, 5 * HOUR), (50.0, DAY)), 8.0, 2.0),
        measured(view((100.0, 5 * HOUR), (90.0, 3 * DAY)), 8.0, 2.0),
    ];
    assert_eq!(decide(&views, &new_turn()), Decision::Use(1, Why::Expiring { reset: NOW + DAY, left: 50.0 }));
    let mut used = vec![];
    for _ in 0..20 {
        let i = pick(&views, &new_turn());
        views[i].running += 1;
        used.push(i);
    }
    assert_eq!(used[..12], [1; 12], "work did not gather on the account that resets tomorrow");
    assert_eq!(used[12..], [2; 8], "the overflow did not follow the same order");
    for v in &views {
        assert!(v.running as f64 * 8.0 <= 100.0, "an account was overfilled");
    }
    assert!(matches!(decide(&views, &new_turn()), Decision::Use(2, Why::Overflow(1))));
}

#[test]
fn a_full_short_window_sends_work_on_and_takes_it_back_when_it_opens() {
    let mut views = [view((100.0, 5 * HOUR), (80.0, 5 * DAY)), view((0.0, HOUR), (50.0, DAY))];
    views[1].state = State::Full(NOW + HOUR);
    assert_eq!(pick(&views, &new_turn()), 0);
    // The reset has passed: the short window is open and its next end is not known.
    views[1].state = State::Open;
    views[1].windows[0] = Window { span: Span::Short, left: 100.0, reset: None };
    assert_eq!(pick(&views, &new_turn()), 1);
    // Conversations that moved in the meantime stay where they are.
    assert_eq!(decide(&views, &Ask { current: Some(0), talking: true, ..new_turn() }), Decision::Use(0, Why::Talking));
}

#[test]
fn equal_weeks_use_the_short_window_that_ends_first() {
    let views = [view((60.0, 4 * HOUR), (50.0, DAY)), view((60.0, HOUR), (50.0, DAY + 60_000))];
    assert_eq!(pick(&views, &new_turn()), 1);
}

#[test]
fn unknown_and_old_readings_come_after_known_room_and_before_waiting() {
    let mut old = view((50.0, HOUR), (50.0, 3 * HOUR));
    old.age_ms = 20 * HOUR;
    let mut full = view((0.0, HOUR), (50.0, DAY));
    full.state = State::Full(NOW + HOUR);
    let views = [unknown(), old, view((50.0, HOUR), (50.0, 6 * DAY)), full];
    assert_eq!(pick(&views, &new_turn()), 2);
    assert_eq!(pick(&views[..2], &new_turn()), 1);
    assert_eq!(decide(&[views[0].clone(), views[3].clone()], &new_turn()), Decision::Use(0, Why::Unknown));
    assert_eq!(decide(&views[3..], &new_turn()), Decision::Wait(Hold::Limit, Some(NOW + HOUR)));
}

#[test]
fn a_turn_that_would_end_in_the_middle_moves_or_waits_for_the_running_ones() {
    let small = measured(view((10.0, HOUR), (50.0, DAY)), 12.0, 1.0);
    let other = view((90.0, HOUR), (90.0, 5 * DAY));
    let talking = Ask { current: Some(0), talking: true, ..new_turn() };
    assert_eq!(pick(&[small.clone(), other.clone()], &talking), 1);
    assert_eq!(pick(std::slice::from_ref(&small), &talking), 0, "work waited although nothing was running");
    let mut busy = small;
    busy.running = 1;
    assert_eq!(decide(&[busy], &new_turn()), Decision::Wait(Hold::Busy, None));
    // A guess about the cost is not a reason to stop work.
    let mut crowded = unknown();
    crowded.running = 30;
    assert_eq!(pick(&[crowded], &new_turn()), 0);
    let unmeasured = view((5.0, HOUR), (50.0, DAY));
    assert_eq!(pick(&[unmeasured, other], &talking), 0, "a guess moved a conversation");
}

#[test]
fn a_model_limit_counts_only_when_the_caller_includes_it() {
    let mut views = [view((90.0, HOUR), (50.0, DAY)), view((90.0, HOUR), (50.0, 5 * DAY))];
    assert_eq!(pick(&views, &new_turn()), 0);
    views[0].windows.push(Window { span: Span::Model, left: 1.0, reset: Some(NOW + DAY) });
    assert_eq!(pick(&views, &new_turn()), 1);
}

#[test]
fn the_owners_choice_order_and_pause_win() {
    let mut views = [view((90.0, HOUR), (90.0, 6 * DAY)), view((90.0, HOUR), (50.0, DAY))];
    assert_eq!(decide(&views, &Ask { manual: true, ..new_turn() }), Decision::Use(0, Why::Manual));
    let chosen = Ask { current: Some(0), chosen: true, ..new_turn() };
    assert_eq!(decide(&views, &chosen), Decision::Use(0, Why::Chosen));
    views[0].state = State::Paused;
    assert_eq!(pick(&views, &chosen), 1);
    views[1].state = State::Paused;
    assert_eq!(decide(&views, &chosen), Decision::Wait(Hold::Paused, None));
    views[1].state = State::SignedOut;
    assert_eq!(decide(&views, &chosen), Decision::SignIn);
}

#[test]
fn the_last_open_account_keeps_a_reserve_for_the_main_chat() {
    let background = Ask { reserve: 10.0, ..new_turn() };
    let mut views = [measured(view((90.0, HOUR), (11.0, DAY)), 5.0, 2.0), view((90.0, HOUR), (50.0, 2 * DAY))];
    assert_eq!(pick(&views, &background), 0, "the other account still had the reserve");
    views[1].state = State::Full(NOW + 2 * DAY);
    assert_eq!(decide(&views, &background), Decision::Wait(Hold::Reserve, Some(NOW + DAY)));
    assert_eq!(pick(&views, &new_turn()), 0, "the main chat could not use its reserve");
}

#[test]
fn use_per_turn_is_learned_from_readings_and_survives_a_reset() {
    let mut m = Meter::default();
    m.finished(Some((90.0, NOW)));
    assert_eq!(m.cost(), None);
    m.finished(None);
    m.finished(Some((84.0, NOW + 5_000)));
    m.finished(Some((81.0, NOW)));
    let cost = m.cost().unwrap();
    assert!((cost - 3.0).abs() < 1e-9, "{cost}");
    m.finished(Some((100.0, NOW + DAY)));
    assert_eq!(m.cost(), Some(cost), "a reset counted as use");
}

/// The earlier rule: the account with the most room, less what running turns may use.
fn most_room(views: &[View]) -> Option<usize> {
    (0..views.len()).filter(|i| views[*i].state == State::Open).max_by(|a, b| {
        let room = |i: usize| views[i].windows.iter().map(|w| w.left).fold(100.0, f64::min) - views[i].running as f64 * 15.0;
        room(*a).total_cmp(&room(*b)).then(b.cmp(a))
    })
}

/// Two weeks with three accounts whose weeks end on different days. Returns the percent lost at
/// the resets, and how many turns had to wait.
fn simulate(choose: impl Fn(&[View]) -> Option<usize>) -> (f64, usize) {
    const SHORT: f64 = 6.0;
    const WEEK: f64 = 1.5;
    let mut now = NOW;
    let mut week_ends = [NOW + DAY, NOW + 3 * DAY, NOW + 6 * DAY];
    let mut short_ends = [NOW + 5 * HOUR; 3];
    let (mut week, mut short) = ([50.0, 100.0, 100.0], [100.0; 3]);
    let (mut lost, mut waited) = (0.0, 0);
    for hour in 0..14 * 24 {
        for i in 0..3 {
            if now >= week_ends[i] {
                lost += week[i];
                (week[i], week_ends[i]) = (100.0, week_ends[i] + 7 * DAY);
            }
            if now >= short_ends[i] {
                (short[i], short_ends[i]) = (100.0, now + 5 * HOUR);
            }
        }
        // Busy days and quiet nights, less in total than the accounts can give.
        let turns = if hour % 24 < 14 { 1 + (hour * 7 % 3) } else { 0 };
        let mut running = [0; 3];
        for _ in 0..turns {
            let views: Vec<View> = (0..3).map(|i| {
                let mut v = view((short[i], 0), (week[i], 0));
                (v.windows[0].reset, v.windows[1].reset) = (Some(short_ends[i]), Some(week_ends[i]));
                v = measured(v, SHORT, WEEK);
                v.running = running[i];
                if week[i] < WEEK { v.state = State::Full(week_ends[i]) } else if short[i] < SHORT { v.state = State::Full(short_ends[i]) }
                v
            }).collect();
            match choose(&views) {
                Some(i) => running[i] += 1,
                None => waited += 1,
            }
        }
        for i in 0..3 {
            short[i] = f64::max(0.0, short[i] - SHORT * running[i] as f64);
            week[i] = f64::max(0.0, week[i] - WEEK * running[i] as f64);
        }
        now += HOUR;
    }
    (lost, waited)
}

#[test]
fn a_simulated_fortnight_wastes_less_and_never_waits_more() {
    let (old_lost, old_waited) = simulate(most_room);
    let (new_lost, new_waited) = simulate(|views| match decide(views, &new_turn()) {
        Decision::Use(i, _) => Some(i),
        _ => None,
    });
    eprintln!("lost {old_lost} -> {new_lost}, waited {old_waited} -> {new_waited}");
    assert!(new_lost < old_lost, "lost {new_lost} percent, before {old_lost}");
    assert!(new_waited <= old_waited, "waited {new_waited} times, before {old_waited}");
}

#[test]
fn an_empty_window_is_a_limit_with_a_time_unless_running_turns_can_free_it() {
    let empty = measured(view((0.0, HOUR), (60.0, DAY)), 8.0, 2.0);
    assert_eq!(decide(&[empty.clone()], &new_turn()), Decision::Wait(Hold::Limit, Some(NOW + HOUR)));
    let mut crowded = measured(view((20.0, HOUR), (60.0, DAY)), 15.0, 2.0);
    crowded.running = 2;
    assert_eq!(decide(&[crowded.clone(), empty.clone()], &new_turn()), Decision::Wait(Hold::Busy, None));
    // What the owner asks does not wait for jobs that can take hours, in a new conversation or an old one.
    assert_eq!(pick(&[crowded.clone(), empty.clone()], &Ask { asked: true, ..new_turn() }), 0);
    assert_eq!(decide(&[crowded], &Ask { asked: true, talking: true, current: Some(0), ..new_turn() }), Decision::Use(0, Why::Talking));
    let full = View { state: State::Full(NOW + HOUR / 2), ..empty.clone() };
    assert_eq!(decide(&[empty, full], &new_turn()), Decision::Wait(Hold::Limit, Some(NOW + HOUR / 2)));
}
