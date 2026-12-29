//! What a project may do without asking, in its own settings.
use super::*;
use jarvis_core::gate::Rights;

#[test]
fn a_project_right_is_off_until_the_owner_turns_it_on() {
    let env = seed();
    let mut h = harness(&env);
    let team = store(&env).team(&env.team_id).unwrap();
    h.state_mut().dialog = Some(Dialog::EditTeam(team));
    settle(&mut h);
    assert_eq!(Rights::load(&store(&env), &env.team_id), Rights::default());
    h.get_by_label("Pusha utan att fråga efter godkänd granskning").click();
    settle(&mut h);
    // Further down than the window is tall, so the owner scrolls there.
    h.get_by_label("Ta skärmdumpar av datorn").scroll_to_me();
    settle(&mut h);
    h.get_by_label("Ta skärmdumpar av datorn").click();
    settle(&mut h);
    let saved = Rights::load(&store(&env), &env.team_id);
    assert!(saved.push_after_review && saved.tools.len() == 1 && saved.tools.contains("screenshot"), "{saved:?}");
    h.get_by_label("Ta skärmdumpar av datorn").click();
    settle(&mut h);
    assert!(Rights::load(&store(&env), &env.team_id).tools.is_empty());
}
