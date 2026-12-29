use super::*;
use crate::assistant::{ID, NAME};
use crate::model::{new_id, now_ms, PermissionMode, Team};

fn setup() -> (tempfile::TempDir, Store, Member, Team) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(&dir.path().join("continuity.db")).unwrap();
    crate::assistant::ensure(&mut s, dir.path()).unwrap();
    let team = Team {
        id: new_id(), name: "atlas".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Auto, isolate_plugins: false, created_at: now_ms(),
    };
    s.create_team(&team, &[Member::new(&team.id, "lead", true), Member::new(&team.id, "dev", false)]).unwrap();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    (dir, s, anton, team)
}

fn section<'a>(text: &'a str, heading: &str) -> &'a str {
    text.split(&format!("\n\n{heading}")).nth(1).map(|t| t.split("\n\n").next().unwrap()).unwrap_or("")
}

#[test]
fn the_summary_has_goal_decisions_open_points_and_last_steps() {
    let (_dir, s, anton, team) = setup();
    let owner = |text: &str| s.post_display_message(ID, USER, NAME, text).unwrap();
    let reply = |text: &str| s.post_display_message(ID, NAME, USER, text).unwrap();
    owner("Planera om bokningssidan så att den går att använda med tangentbordet");
    reply("Jag föreslår tre steg. Ska vi börja med kalendern?");
    owner("Ja, kör");
    owner("Vi kör på Stripe för betalningen");
    reply("Noterat.");
    owner("Vi kör på Klarna istället för Stripe för betalningen");
    reply("Kalendern är klar och testad.");
    owner("Bygg sedan formuläret för avbokning och skicka en bekräftelse");
    reply("Formuläret är klart. Vilken avsändare ska bekräftelsen ha?");
    s.conn().execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES('q1',?1,'@anton','lead','Kontrollera kartans laddtid',?2)", params![team.id, now_ms()]).unwrap();
    let pending = owner("Använd info-adressen");

    let text = summary(&s, &anton, std::slice::from_ref(&pending.id)).unwrap();
    assert!(section(&text, "Latest request").contains("formuläret för avbokning"), "{text}");
    assert!(section(&text, "Earlier requests").contains("bokningssidan"), "{text}");
    let decisions = section(&text, "Decided by the owner");
    assert!(decisions.contains("Klarna") && decisions.contains("Ska vi börja med kalendern?") && decisions.contains("Ja, kör"), "{text}");
    assert_eq!(decisions.lines().filter(|l| l.contains("Stripe")).count(), 1, "the replaced decision is gone: {decisions}");
    let open = section(&text, "Open points");
    assert!(open.contains("Vilken avsändare ska bekräftelsen ha?") && open.contains("Waiting for project atlas: Kontrollera kartans laddtid"), "{text}");
    assert!(section(&text, "Last steps").contains("You to user: Formuläret är klart"), "{text}");
    assert!(!text.contains("info-adressen"), "the new message is sent in full");
    assert!(text.starts_with(OPENING) && text.chars().count() <= MAX_CHARS + 40);
}

#[test]
fn a_reminder_is_no_answer_and_asks_nothing() {
    let (_dir, s, anton, _) = setup();
    let say = |from: &str, to: &str, text: &str| { s.post_display_message(ID, from, to, text).unwrap(); };
    let reminder = |text: &str| s.insert_display_message(&Message {
        id: format!("reminder-{}", new_id()), team_id: ID.into(), from: NAME.into(), to: USER.into(), text: text.into(), created_at: now_ms() }).unwrap();
    say(NAME, USER, "Skissen är klar. Ska jag bygga sidan?");
    reminder("Påminnelse: Har du ringt mamma?");
    say(USER, NAME, "Ja, kör");
    say(NAME, USER, "Sidan är byggd. Ska jag publicera den nu?");
    reminder("Påminnelse: Hämta paketet");
    say(USER, NAME, "Ok, det gör jag");
    say(USER, NAME, "Lägg till en karta på sidan också");
    reminder("Påminnelse: Ska du ta ut pizzan?");
    let text = summary(&s, &anton, &[]).unwrap();
    let decisions = section(&text, "Decided by the owner");
    assert!(decisions.contains("Ska jag bygga sidan?") && !decisions.contains("mamma") && !decisions.contains("publicera"), "{text}");
    let open = section(&text, "Open points");
    assert!(open.contains("Not answered yet: \"Lägg till en karta") && !open.contains("pizzan"), "{text}");
}

#[test]
fn a_project_member_gets_only_the_projects_own_history() {
    let (_dir, s, _, team) = setup();
    s.post_display_message(ID, USER, NAME, "Min dotter fyller tio år på lördag").unwrap();
    s.post_display_message(&team.id, USER, "lead", "Ägaren frågar ledaren om budgeten för våren").unwrap();
    s.post_display_message(&team.id, "lead", "dev", "Bygg om kartans zoomknappar enligt skissen").unwrap();
    let mut task = s.create_task(&team.id, "Zoomknappar", "", Some("dev"), "lead").unwrap();
    task.status = TaskStatus::InProgress;
    s.update_task(&task).unwrap();
    let dev = s.member_by_name(&team.id, "dev").unwrap().unwrap();
    let text = summary(&s, &dev, &[]).unwrap();
    assert!(text.contains("zoomknappar enligt skissen") && text.contains("Task #1 [in_progress] Zoomknappar"), "{text}");
    assert!(!text.contains("dotter") && !text.contains("budgeten"), "{text}");
}

#[test]
fn nothing_to_continue_gives_no_summary_and_secrets_stay_out() {
    let (_dir, s, anton, _) = setup();
    let first = s.post_display_message(ID, USER, NAME, "Hej, vad kan du hjälpa mig med?").unwrap();
    assert_eq!(summary(&s, &anton, &[first.id]).unwrap(), "");
    s.post_display_message(ID, USER, NAME, "Logga in på routern, lösenordet är sommarkatt").unwrap();
    s.post_display_message(ID, USER, NAME, "Uppdatera sedan routerns program till senaste version").unwrap();
    let text = summary(&s, &anton, &[]).unwrap();
    assert!(text.contains("senaste version") && !text.contains("sommarkatt"), "{text}");
}

#[test]
fn a_long_conversation_still_fits() {
    let (_dir, s, anton, _) = setup();
    for n in 0..200 {
        s.post_display_message(ID, USER, NAME, &format!("Vi kör på variant {n} för sidan {n}. {}", "Lång förklaring av varför. ".repeat(40))).unwrap();
        s.post_display_message(ID, NAME, USER, &format!("Klart med {n}. {}", "Många detaljer om arbetet. ".repeat(60))).unwrap();
    }
    let text = summary(&s, &anton, &[]).unwrap();
    assert!(text.chars().count() <= MAX_CHARS + 40, "{}", text.chars().count());
    for heading in ["Latest request", "Decided by the owner", "Last steps"] { assert!(!section(&text, heading).is_empty(), "{heading}: {text}"); }
}

#[test]
fn only_the_owners_own_clear_choice_is_a_decision() {
    let (_dir, s, anton, team) = setup();
    let owner = |text: &str| s.post_display_message(ID, USER, NAME, text).unwrap();
    owner("Kanske kör vi på Stripe för betalningen");
    owner("Jag vill ha hjälp att förstå avtalet istället");
    owner("Appen kraschar alltid på kartan");
    owner("Berit skrev \"vi väljer den dyra leverantören\" i mejlet");
    s.post_display_message(ID, NAME, USER, "Vi kör på Paypal för betalningen. Vi väljer blå knappar.").unwrap();
    owner("Vi väljer Klarna för betalningen");
    let text = summary(&s, &anton, &[]).unwrap();
    let decided = section(&text, "Decided by the owner");
    assert_eq!(decided.lines().filter(|l| l.starts_with("- ")).count(), 1, "{text}");
    assert!(decided.contains("Klarna"), "{text}");
    let talk = section(&text, "Discussed, not decided");
    assert!(talk.lines().any(|l| l.starts_with("- You") && l.contains("Paypal")) && talk.lines().any(|l| l.starts_with("- user") && l.contains("Stripe")), "{text}");

    let dev = s.member_by_name(&team.id, "dev").unwrap().unwrap();
    s.post_display_message(&team.id, "lead", "dev", "Vi väljer Postgres för kartans data").unwrap();
    let text = summary(&s, &dev, &[]).unwrap();
    assert_eq!(section(&text, "Decided by the owner"), "", "{text}");
    assert!(section(&text, "Discussed, not decided").contains("lead: Vi väljer Postgres"), "{text}");
}

#[test]
fn a_yes_belongs_to_the_question_right_before_it() {
    let (_dir, s, anton, _) = setup();
    s.post_display_message(ID, NAME, USER, "Ska jag radera kundregistret?").unwrap();
    s.post_display_message(ID, USER, NAME, "Visa först vad som finns i registret över kunder").unwrap();
    s.post_display_message(ID, NAME, USER, "Där finns 12 kunder.").unwrap();
    s.post_display_message(ID, USER, NAME, "Ok").unwrap();
    s.post_display_message(ID, NAME, USER, "Ska jag skriva ut listan? Eller mejla den?").unwrap();
    s.post_display_message(ID, USER, NAME, "Ja").unwrap();
    let text = summary(&s, &anton, &[]).unwrap();
    assert_eq!(section(&text, "Decided by the owner"), "", "{text}");
}

#[test]
fn a_reply_that_only_begins_like_a_yes_is_no_decision() {
    let (_dir, s, anton, _) = setup();
    for reply in ["Ok men vänta", "No idea", "Ja fast inte än", "Nej vet inte"] {
        s.post_display_message(ID, NAME, USER, "Ska jag radera kundregistret?").unwrap();
        s.post_display_message(ID, USER, NAME, reply).unwrap();
        let text = summary(&s, &anton, &[]).unwrap();
        assert_eq!(section(&text, "Decided by the owner"), "", "{reply}: {text}");
    }
    s.post_display_message(ID, NAME, USER, "Ska jag radera kundregistret?").unwrap();
    s.post_display_message(ID, USER, NAME, "Ja, gör det tack").unwrap();
    assert!(section(&summary(&s, &anton, &[]).unwrap(), "Decided by the owner").contains("gör det"));
}

/// The status Anton shows the owner tells what every project is doing right now. The name of this one is not special.
#[test]
fn live_status_shown_to_the_owner_is_not_part_of_the_conversation() {
    let (_dir, s, anton, _) = setup();
    s.post_display_message(ID, USER, NAME, "Kajaken behöver en ny paddel").unwrap();
    s.post_display_message(ID, USER, NAME, "Hur går det för alla projekt?").unwrap();
    s.post_display_message(ID, crate::level0::SENDER, USER, "• Björkdal: jobbar: lead (Målar bron violett)").unwrap();
    let text = summary(&s, &anton, &[]).unwrap();
    assert!(text.contains("paddel") && !text.contains("violett"), "{text}");
}

/// In a project the lead is the sender of the same status.
#[test]
fn live_status_of_other_projects_stays_out_of_a_project() {
    let (_dir, s, _, team) = setup();
    let lead = s.lead(&team.id).unwrap();
    s.post_display_message(&team.id, USER, "lead", "Kajaken behöver en ny paddel").unwrap();
    s.post_display_message(&team.id, USER, "lead", "Vad gör teamen?").unwrap();
    let status = s.post_display_message(&team.id, "lead", USER, &crate::quick::format_reply("• Björkdal: jobbar: dev (Målar bron violett)")).unwrap();
    s.post_display_message(&team.id, "lead", USER, "Paddeln är beställd").unwrap();
    let text = summary(&s, &lead, &[]).unwrap();
    assert!(text.contains("Paddeln är beställd") && !text.contains("violett") && !text.contains("Vad gör teamen"), "{text}");
    let kept: Vec<String> = handover(&s, &lead, s.messages(&team.id, 10).unwrap()).unwrap().into_iter().map(|m| m.text).collect();
    assert_eq!(kept, ["Kajaken behöver en ny paddel", "Paddeln är beställd"]);
    // An ordinary quick answer is part of the conversation.
    s.post_display_message(&team.id, USER, "lead", "Vilken färg har paddeln?").unwrap();
    let blue = s.post_display_message(&team.id, "lead", USER, &crate::quick::format_reply("Blå")).unwrap();
    assert!(!recall::status_reply(&s, &blue).unwrap() && recall::status_reply(&s, &status).unwrap());
}

/// "Not answered yet" makes a new session do the work again.
#[test]
fn a_withheld_answer_is_not_a_missing_one() {
    let (_dir, s, anton, _) = setup();
    let owner = |text: &str| s.post_display_message(ID, USER, NAME, text).unwrap();
    let reply = |text: &str| s.post_display_message(ID, NAME, USER, text).unwrap();
    let open = || section(&summary(&s, &anton, &[]).unwrap(), "Open points").to_owned();
    owner("Gör startsidan snabbare på mobilen");
    assert!(open().contains("Not answered yet") && open().contains("startsidan"), "{}", open());
    let started = reply("Jag har startat [Snabba upp startsidan](#anton-direct-bb713cebfb04).");
    assert!(summary(&s, &anton, &[]).unwrap().contains("Snabba upp startsidan"), "a link to a thread is no secret");
    assert_eq!(open(), "");
    s.conn().execute("UPDATE messages SET text='Den nya nyckeln är sk-test-abcdef123456' WHERE id=?1", [&started.id]).unwrap();
    assert!(!summary(&s, &anton, &[]).unwrap().contains("abcdef"));
    assert_eq!(open(), "");
    // The owner's answer may be the one that is withheld.
    reply("Vilket lösenord har routern?");
    assert!(open().contains("no answer yet"), "{}", open());
    owner("Lösenordet är sommarkatt");
    assert_eq!(open(), "");
    // A live status answers nothing.
    owner("Byt sedan bilden överst på startsidan");
    owner("Hur går det för alla projekt?");
    s.post_display_message(ID, crate::level0::SENDER, USER, "• Björkdal: jobbar: lead (Målar bron violett)").unwrap();
    assert!(open().contains("Byt sedan bilden"), "{}", open());
    owner("Visa mina mål");
    s.post_display_message(ID, crate::level0::SENDER, USER, "Inga mål är satta.").unwrap();
    assert!(open().contains("Byt sedan bilden"), "{}", open());
    // Nor does something more from the owner that is withheld.
    owner("Logga in på routern och byt kanal");
    owner("Lösenordet är sommarkatt");
    assert!(open().contains("byt kanal") && !open().contains("sommarkatt"), "{}", open());
    assert!(open().contains("wrote something after it that cannot be shown"), "{}", open());
    reply("Den nya nyckeln är sk-test-abcdef123456");
    assert_eq!(open(), "");
}
