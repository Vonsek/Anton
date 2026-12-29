//! The same answered turn with two different next messages. Only the continuation
//! belongs to the prompt and its saved selection, even if a new topic follows immediately.
use super::{now_ms, said, search, section, setup, Given, Message, USER};
use crate::assistant::{ID, NAME};

struct Exchange {
    request: &'static str,
    reply: &'static str,
    query: &'static str,
}

impl Exchange {
    fn check(&self, next: &str, include: bool) {
        let (_dir, s, anton) = setup();
        let original = said(&s, ID, USER, NAME, self.request);
        said(&s, ID, NAME, USER, self.reply);
        let follow = said(&s, ID, USER, NAME, next);
        let turn = Message {
            id: "current".into(), team_id: ID.into(), from: USER.into(), to: NAME.into(),
            text: self.query.into(), created_at: now_ms(),
        };
        let found = section(&s, &anton, &[turn], false, &Given::default()).unwrap();
        assert!(found.text.contains(self.reply), "lost the original answer: {}", found.text);
        assert!(found.shown.contains(&format!("m:{}", original.id)));
        assert_eq!(found.text.contains(next), include, "next={next:?} {}", found.text);
        assert_eq!(found.shown.contains(&format!("m:{}", follow.id)), include, "{:?}", found.shown);
        if !include {
            // Explicit search excludes the currently unanswered turn.
            said(&s, ID, NAME, USER, "Noterat.");
            let history = search(&s, &anton, next, &[]).unwrap();
            assert!(history.contains(next), "the owner can still find the new topic: {history}");
        }
    }
}

const GLASS: Exchange = Exchange {
    request: "Vilken tjocklek valde vi för glasskivan till bordet?",
    reply: "Glasmästaren föreslog 14 millimeter.",
    query: "Vad valde vi för tjocklek på glasskivan till bordet?",
};

#[test]
fn a_new_order_with_a_quantity_is_not_a_correction_to_the_old_order() {
    GLASS.check("Ta 18 i stället.", true);
    GLASS.check("Beställ 8 liter färg till kökstaket.", false);
}

#[test]
fn an_unrelated_statement_after_an_answer_starts_a_different_subject() {
    GLASS.check("Han räknade om, nu blir det 16.", true);
    GLASS.check("Bilverkstaden stänger tidigare på onsdag.", false);
}

#[test]
fn a_question_about_an_option_can_refer_to_the_answer_without_repeating_the_noun() {
    GLASS.check("Kan man få den med rundade hörn?", true);
    GLASS.check("Vem öppnar föreningslokalen på söndag?", false);
}

#[test]
fn a_shared_name_is_not_enough_to_attach_a_new_request() {
    let turn = Exchange {
        request: "Hur många exemplar av visboken vill Malin ha?",
        reply: "Hon önskade 25 tryckta exemplar.",
        query: "Hur många exemplar av visboken önskades?",
    };
    turn.check("Kan Malin få den med blå rygg?", true);
    turn.check("Kan Malin hämta matkassen hos grannen?", false);
}

#[test]
fn an_english_topic_switch_keeps_the_earlier_answer_available() {
    let turn = Exchange {
        request: "What alloy did we specify for the door handles?",
        reply: "The invoice lists brushed brass.",
        query: "Which alloy did we choose for the door handles?",
    };
    turn.check("Actually use the polished finish instead.", true);
    turn.check("Could we have them in a satin finish?", true);
    turn.check("Book a cabin for 9 guests.", false);
    turn.check("The choir rehearses at sunset on Tuesday.", false);
}

#[test]
fn a_short_response_or_a_following_detail_is_not_lost() {
    GLASS.check("Ta 18.", true);
    GLASS.check("Är glasskivan beställd?", true);
    GLASS.check("Och glöm inte fasningen.", true);
    GLASS.check("Glasmästaren ringde tillbaka om leveransen.", true);
    GLASS.check("Nej, välj den tunnare varianten.", true);
}
