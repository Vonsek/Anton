use super::*;
use crate::{assistant::{ID, NAME}, prefs::Prefs};

fn query(text: &str) -> Message {
    Message { id: "new".into(), team_id: ID.into(), from: USER.into(), to: NAME.into(),
        text: text.into(), created_at: now_ms() }
}

const QUESTION: &str = "Hur ofta vattnar vi tomatplantorna i växthuset?";
const ANSWER: &str = "Varannan kväll, även på helger.";
const REPHRASED: &str = "How frequently should we water the greenhouse tomatoes?";

#[test]
#[ignore = "the local model must skip an oversized past question without skipping other sources"]
fn one_candidate_outside_the_model_window_does_not_hide_the_others() {
    let (_dir, s, anton) = setup();
    let oversized = format!("Passar detta mönster på mattan {}?", "x ".repeat(135));
    assert!(oversized.len() <= 320);
    let rows = [
        ("Vem tar emot deltagarna på konferensen?", "Alma tar emot vid dörren."),
        (oversized.as_str(), "Frågan är för lång."),
        (QUESTION, ANSWER),
    ];
    let now = now_ms();
    let mut ids = Vec::new();
    for (i,(q,a)) in rows.into_iter().enumerate() {
        let at = now - (3 - i64::try_from(i).unwrap()) * 4 * 3_600_000;
        let request = said(&s, ID, USER, NAME, q);
        let reply = said(&s, ID, NAME, USER, a);
        for (m,offset) in [(&request,0),(&reply,1)] {
            s.conn().execute("UPDATE messages SET created_at=?1 WHERE id=?2",
                rusqlite::params![at + offset, m.id]).unwrap();
        }
        ids.push(format!("m:{}", request.id));
    }
    let recall = |q| section(&s, &anton, &[query(q)], false, &Given::default()).unwrap();
    // This valid result comes after the oversized entry, including on a warm cache.
    for _ in 0..2 {
        let result = recall(REPHRASED);
        assert_eq!(result.shown, [ids[2].clone()]);
        assert!(result.text.contains(ANSWER));
    }
    let exact = recall(&oversized);
    assert!(exact.text.contains("Frågan är för lång."), "word search must remain available");
}

#[test]
#[ignore = "the local model should not rely on a shared frequency word"]
fn the_question_form_alone_does_not_link_two_short_requests() {
    let (_dir, s, anton) = setup();
    said(&s, ID, USER, NAME, "Hur ofta tvättar vi köksgardinerna?");
    said(&s, ID, NAME, USER, "Var sjätte månad.");
    let recalled = ask(&s, &anton, "Hur ofta tränar en boxare?");
    assert!(recalled.is_empty(), "{recalled}");
}

#[test]
#[ignore = "the local model should check incidental word matches independently"]
fn shared_question_words_do_not_admit_other_purchases_alongside_the_correct_answer() {
    let (_dir, s, anton) = setup();
    said(&s, ID, USER, NAME, "How much did it cost to fix the porch roof?");
    said(&s, ID, NAME, USER, "The builder only charged for materials.");
    said(&s, ID, USER, NAME, "Hur mycket kostade det att frakta pianot till verkstaden?");
    said(&s, ID, NAME, USER, "Transporten kostade två tusen.");
    let recalled = ask(&s, &anton, "How much did it cost to transport the piano to the workshop?");
    assert!(recalled.contains("två tusen"), "{recalled}");
    assert!(!recalled.contains("builder"), "{recalled}");
}

#[test]
#[ignore = "the local model must distinguish dates in otherwise identical questions"]
fn matching_sentence_does_not_override_an_explicit_day_or_room() {
    let (_dir, s, anton) = setup();
    said(&s, ID, USER, NAME, "När öppnar sporthallen på lördag?");
    said(&s, ID, NAME, USER, "Strax efter frukost.");
    said(&s, ID, USER, NAME, "Vem har nyckeln till rum 810?");
    said(&s, ID, NAME, USER, "Receptionisten på plan tre.");
    for (q, expected) in [
        ("När öppnar sporthallen på lördag?", "efter frukost"),
        ("Vem har nyckeln till rum 810?", "plan tre"),
    ] {
        assert!(ask(&s, &anton, q).contains(expected), "{q}");
    }
    for q in ["När öppnar sporthallen på söndag?", "Vem har nyckeln till rum 811?"] {
        let unrelated = ask(&s, &anton, q);
        assert!(unrelated.is_empty(), "{q} got {unrelated}");
    }
}

#[test]
#[ignore = "the local model must not link different identifiers or appointments"]
fn matching_sentence_does_not_override_an_explicit_identifier() {
    let (_dir, s, anton) = setup();
    said(&s, ID, USER, NAME, "När skickas order XT89 till kunden?");
    said(&s, ID, NAME, USER, "Nästa torsdag med kvällsposten.");
    said(&s, ID, USER, NAME, "Vilket material valde vi till trappstegen?");
    said(&s, ID, NAME, USER, "Oljad ek.");
    let answer = ask(&s, &anton, "When will order XT89 be sent to the customer?");
    assert!(answer.contains("Nästa torsdag"), "{answer}");
    for query in ["When will order XT98 be sent to the customer?",
                  "How much did the new stair treads cost?"] {
        let unrelated = ask(&s, &anton, query);
        assert!(unrelated.is_empty(), "{query} got {unrelated}");
    }
}

#[test]
#[ignore = "a local embedding may match a subject while missing what the owner asked"]
fn matching_the_subject_does_not_make_another_answer_useful() {
    let (_dir, s, anton) = setup();
    said(&s, ID, USER, NAME, "När hålls den årliga konferensen för arkitekter?");
    said(&s, ID, NAME, USER, "Onsdagen före midsommar.");
    said(&s, ID, USER, NAME, "Hur ofta rengör vi akvariet i väntrummet?");
    said(&s, ID, NAME, USER, "Var tredje vecka.");
    let ask_for = |line: &str| ask(&s, &anton, line);
    let wanted = ask_for("When is the annual architects' conference?");
    assert!(wanted.contains("Onsdagen före midsommar."), "{wanted}");
    for query in ["Where is the annual architects' conference?",
                  "Who cleans the aquarium in the waiting room?",
                  "How much is the annual architects' conference?"] {
        let unrelated = ask_for(query);
        assert!(unrelated.is_empty(), "{query} got {unrelated}");
    }
}

#[test]
#[ignore = "requires the local model files and transient databases"]
fn a_transient_profile_reads_its_own_index_again_after_comparison() {
    for answer in ["Bara på kvällen.", "Fyra gånger i veckan."] {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open_in_memory().unwrap();
        crate::assistant::ensure(&mut s, dir.path()).unwrap();
        let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
        said(&s, ID, USER, NAME, QUESTION);
        said(&s, ID, NAME, USER, answer);
        assert!(ask(&s, &anton, REPHRASED).contains(answer));
    }
}

#[test]
#[ignore = "requires the local model files and uses only synthetic conversations"]
fn a_translation_reaches_the_correct_answer_once_and_respects_forgetting() {
    let (_dir, s, anton) = setup();
    let source = said(&s, ID, USER, NAME, QUESTION);
    said(&s, ID, NAME, USER, ANSWER);
    let recall = |given: &Given, resuming| section(&s, &anton, &[query(REPHRASED)], resuming, given).unwrap();
    let found = recall(&Given::default(), false);
    assert!(found.text.contains(ANSWER), "translation missed: {}", found.text);
    assert_eq!(found.shown, [format!("m:{}", source.id)]);
    assert!(recall(&found.shown.into_iter().collect(), false).text.is_empty());
    assert!(recall(&Given::default(), true).text.is_empty());
    let mut prefs = Prefs::load(&s);
    prefs.project_advice = false;
    prefs.save(&s).unwrap();
    assert!(recall(&Given::default(), false).text.is_empty());
    prefs.project_advice = true;
    prefs.save(&s).unwrap();
    assert!(recall(&Given::default(), false).text.contains(ANSWER));
    s.conn().execute("INSERT OR REPLACE INTO owner_lesson_messages(message_id,lesson_id,forgotten) VALUES(?1,'',1)", [&source.id]).unwrap();
    assert!(recall(&Given::default(), false).text.is_empty());
}

#[test]
#[ignore = "requires the local model files and uses only synthetic conversations"]
fn no_reuse_after_the_answer_changes_or_becomes_private() {
    let (_dir, s, anton) = setup();
    said(&s, ID, USER, NAME, QUESTION);
    let answer = said(&s, ID, NAME, USER, ANSWER);
    assert!(ask(&s, &anton, REPHRASED).contains(ANSWER));
    s.conn().execute("UPDATE messages SET text='Bara på morgonen.' WHERE id=?1", [&answer.id]).unwrap();
    let current = ask(&s, &anton, REPHRASED);
    assert!(current.contains("Bara på morgonen.") && !current.contains(ANSWER));
    s.conn().execute("UPDATE messages SET text='Lösenordet till routern är sommarkatt' WHERE id=?1", [&answer.id]).unwrap();
    assert!(ask(&s, &anton, REPHRASED).is_empty());
}

#[test]
#[ignore = "requires the local model files and uses only synthetic conversations"]
fn a_suggestion_from_a_project_or_discord_cannot_drive_this_lookup() {
    let (_dir, mut s, anton) = setup();
    let team = project(&mut s, "Plants");
    said(&s, &team.id, USER, "lead", QUESTION);
    said(&s, &team.id, "lead", USER, "Fel projekt.");
    said(&s, ID, crate::assistant::DISCORD, NAME, QUESTION);
    said(&s, ID, NAME, USER, "Annan källa.");
    assert!(ask(&s, &anton, REPHRASED).is_empty());
    said(&s, ID, USER, NAME, QUESTION);
    said(&s, ID, NAME, USER, ANSWER);
    let normal = ask(&s, &anton, REPHRASED);
    assert!(normal.contains(ANSWER) && !normal.contains("Fel projekt") && !normal.contains("Annan källa"));
    let mut from_elsewhere = query(REPHRASED);
    from_elsewhere.from = crate::assistant::DISCORD.into();
    assert!(section(&s, &anton, &[from_elsewhere], false, &Given::default()).unwrap().text.is_empty());
    let project_member = s.member_by_name(&team.id,"lead").unwrap().unwrap();
    assert!(!ask(&s, &project_member, REPHRASED).contains(ANSWER));
    assert!(!search(&s, &anton, REPHRASED, &[]).unwrap().contains(ANSWER));
}
