//! "Prislapp": the line below the composer.
use super::*;
use jarvis_core::price::{Answer, Basis, Price};

const WISH: &str = "Bygg en hemsida åt biblioteket med öppettider, karta och en sida för barnen";

#[test]
fn price_of_a_wish_is_shown_below_the_composer() {
    let env = seed();
    seed_jarvis(&env);
    let mut h = harness(&env);
    h.state_mut().go(Route::Home);
    h.state_mut().idea = WISH.into();
    crate::price::pretend(h.state_mut(), jarvis_core::assistant::ID, WISH, Answer::Price(Price {
        basis: Basis::Alike, jobs: 5, time: (900_000, 1_500_000), week: Some((1.4, 2.6)), like: vec!["Kaféets hemsida".into(), "Frisörens hemsida".into()],
    }));
    settle(&mut h);
    let line = h.get_by_label_contains("Ungefär 15–25 min · 1–3 % av en vecka");
    line.hover();
    save(&mut h, "120-prislapp");
    crate::price::pretend(h.state_mut(), jarvis_core::assistant::ID, WISH, Answer::TooFew);
    settle(&mut h);
    assert!(h.query_by_label("För få liknande jobb för att säga vad det tar").is_some());
    h.state_mut().idea.clear();
    settle(&mut h);
    assert!(h.query_by_label("För få liknande jobb för att säga vad det tar").is_none());
}
