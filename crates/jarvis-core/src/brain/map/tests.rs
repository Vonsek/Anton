use super::{read, Chat, Kind, Relation};
use crate::assistant::{ID, NAME};
use crate::brain::taught;
use crate::memory::{self, private};
use crate::model::{Member, Message, PermissionMode, Team, EVERYONE, USER};
use crate::store::Store;

fn setup() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    for id in [ID, "anton-direct-one", "anton-direct-two", "atlas"] {
        let team = Team {
            id: id.into(), name: id.into(), description: String::new(), project_path: "C:/work/atlas".into(),
            permission_mode: PermissionMode::Auto, isolate_plugins: false, created_at: 1,
        };
        if id == "atlas" {
            s.create_team(&team, &[Member::new(id, "chief", true), Member::new(id, "dev", false)]).unwrap();
        } else {
            s.insert_workspace(&team, &[Member::new(id, NAME, false)]).unwrap();
        }
    }
    s
}

fn direct(team: &str) -> Chat {
    Chat { team: team.into(), conversation: None }
}

fn project(name: &str) -> Chat {
    Chat { team: "atlas".into(), conversation: Some(name.into()) }
}

fn share(s: &Store, team: &str, message: &Message, text: &str) {
    let source = memory::Source {
        who: message.to.clone(), kind: "agent".into(), team_id: Some(team.into()), message_id: Some(message.id.clone()),
    };
    assert!(memory::remember_from(s, text, source).unwrap());
}

#[test]
fn previews_keep_the_sender_and_link_title_without_changing_the_source() {
    let s = setup();
    let ask = s.post_display_message(ID, USER, NAME, "⚡ Jag behöver länken till byggritningen").unwrap();
    share(&s, ID, &ask, "Öppna byggritningen först");
    let link = crate::threads::links::link("Byggritningen", "anton-direct-one");
    let answer = s.post_display_message(ID, NAME, USER, &crate::quick::format_reply(&format!("Se {link}."))).unwrap();
    let graph = read(&s, &direct(ID)).unwrap();
    let message = |m: &Message| graph.nodes.iter()
        .find(|n| n.kind == Kind::Message && n.source.as_ref() == Some(&m.id)).unwrap();
    assert_eq!(message(&ask).from.as_deref(), Some(USER));
    assert_eq!(message(&ask).text, ask.text);
    assert_eq!(message(&answer).from.as_deref(), Some(NAME));
    assert_eq!(message(&answer).text, "Se Byggritningen.");
    assert!(graph.nodes.iter().any(|n| n.kind == Kind::Shared && n.from.is_none()));
    assert_eq!(s.message(&answer.id).unwrap().as_ref(), Some(&answer));
}

#[test]
fn same_text_in_two_chats_does_not_make_a_source() {
    let s = setup();
    let one = "anton-direct-one";
    let two = "anton-direct-two";
    let m = s.post_display_message(one, USER, NAME, "Skriv alltid datum i rapporter").unwrap();
    s.post_display_message(two, USER, NAME, &m.text).unwrap();
    let anton = s.member_by_name(one, NAME).unwrap().unwrap();
    let note = private::add_from_anton(&s, &anton, "datum i rapporter", &m.id, None).unwrap();
    taught::observe(&s, &anton, std::slice::from_ref(&m)).unwrap();
    share(&s, one, &m, "Kom ihåg rapportdatum");
    share(&s, two, &m, "Felaktig källhänvisning");
    let graph = read(&s, &direct(one)).unwrap();
    assert_eq!(graph.nodes.len(), 4, "{graph:?}");
    for kind in [Kind::Private, Kind::Shared, Kind::Rule] {
        let i = graph.nodes.iter().position(|n| n.kind == kind).unwrap();
        assert_eq!(graph.nodes[i].source.as_ref(), Some(&m.id));
        assert!(graph.edges.iter().any(|e| e.a == i && graph.nodes[e.b].id == format!("m:{}", m.id) && e.relation == Relation::Source));
    }
    let other = read(&s, &direct(two)).unwrap();
    assert_eq!(other.nodes.len(), 1, "{other:?}");
    assert_eq!(other.nodes[0].kind, Kind::Message);
    let revision = s.chat_revision(one).unwrap();
    private::forget(&s, &note).unwrap();
    assert_eq!(revision, s.chat_revision(one).unwrap());
    assert!(read(&s, &direct(one)).unwrap().nodes.iter().all(|n| n.kind != Kind::Private));
}

#[test]
fn selected_conversation_matches_the_chat_tabs_and_rejects_unknown_views() {
    let s = setup();
    let say = |from, to, text| s.post_display_message("atlas", from, to, text).unwrap();
    say(USER, "lead", "Via mobilen");
    say(USER, "chief", "Till ledaren");
    let own = say(USER, "dev", "Direkt till utvecklaren");
    share(&s, "atlas", &own, "Kom ihåg ritningen");
    say("dev", USER, "Svar till ägaren");
    say(USER, EVERYONE, "Till gruppen");
    say("dev", "chief", "Intern diskussion");
    let check = |name, expected: &[&str]| {
        let g = read(&s, &project(name)).unwrap();
        assert_eq!(g.nodes.len(), expected.len(), "{g:?}");
        for n in g.nodes { assert!(expected.contains(&n.text.as_str()), "{n:?}"); }
    };
    check("dev", &["Direkt till utvecklaren", "Kom ihåg ritningen", "Svar till ägaren"]);
    check("chief", &["Via mobilen", "Till ledaren", "Svar till ägaren"]);
    check(EVERYONE, &["Till gruppen", "Intern diskussion"]);
    for invalid in [project("unknown"), direct("atlas"), direct("anton-direct-missing"), Chat { team: ID.into(), conversation: Some(NAME.into()) }] {
        assert!(read(&s, &invalid).is_err());
    }
}

#[test]
fn last_selection_shows_older_messages_only_while_the_request_is_visible() {
    use crate::brain::Given;
    let s = setup();
    let dev = s.member_by_name("atlas", "dev").unwrap().unwrap();
    let chat = project("dev");
    let post = |to: &str, body: &str| s.post_display_message("atlas", USER, to, body).unwrap();
    let original = post("dev", "Vilket material valde vi i foajén?");
    // Keep this source strictly older even when a batch of inserts shares a millisecond.
    s.conn().execute("UPDATE messages SET created_at=1 WHERE id=?1", [&original.id]).unwrap();
    let other = post("chief", "Ska vi måla om väggen?");
    let sensitive = post("dev", "Lösenordet till routern är sommarkatt");
    let forgotten = post("dev", "Gammalt alternativ i foajén");
    s.conn().execute("INSERT INTO owner_lesson_messages(message_id,lesson_id,forgotten) VALUES(?1,'',1)", [&forgotten.id]).unwrap();
    let fill = || for i in 0..super::MESSAGES { post("dev", &format!("En senare händelse nummer {i}")); };
    fill();
    let question = post("dev", "What did we choose for the lobby?");
    assert_eq!(read(&s, &chat).unwrap().nodes.len(), super::MESSAGES);
    let mut keys: Vec<_> = [&other, &sensitive, &forgotten].iter().map(|m| format!("m:{}", m.id)).collect();
    keys.push(format!("e:0123456789abcdef:{}", original.id));
    keys.push(format!("m:{}", original.id));
    Given { inbox: vec![question.id.clone()], now: keys, earlier: Default::default() }.save(&s, &dev, true).unwrap();
    assert_eq!(message_uses(&s, &chat), [(original.id.clone(), question.id)]);
    let g = read(&s, &chat).unwrap();
    assert_eq!(g.nodes.len(), super::MESSAGES + 1);
    assert_eq!(g.nodes.last().unwrap().text, original.text);
    for m in [&other, &sensitive, &forgotten] {
        assert!(g.nodes.iter().all(|n| n.source.as_ref() != Some(&m.id)));
    }
    let searched = super::read_matching(&s, &chat, "foajén").unwrap();
    assert_eq!(searched.nodes.iter().filter(|n| n.source.as_ref() == Some(&original.id)).count(), 1);
    fill();
    assert_eq!(read(&s, &chat).unwrap().nodes.len(), super::MESSAGES);
    assert!(message_uses(&s, &chat).is_empty());
}

#[test]
#[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
#[ignore = "requires the local model files and an isolated synthetic chat"]
fn translated_request_reveals_its_older_source_without_an_unrelated_follow_up() {
    use crate::brain::{before_message, Turn};
    let s = setup();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    let chat = direct(ID);
    let say = |line: &str| s.post_display_message(ID, USER, NAME, line).unwrap();
    let old = say("Hur ofta vattnar vi tomatplantorna i växthuset?");
    let reply = s.post_display_message(ID, NAME, USER, "Varannan kväll, även på helger.").unwrap();
    let other = say("Bilverkstaden stänger tidigare på onsdag.");
    let past = crate::model::now_ms() - 6 * 3_600_000;
    for (offset, line) in [(0, &old), (1, &reply), (2, &other)] {
        s.conn().execute("UPDATE messages SET created_at=?1 WHERE id=?2",
            rusqlite::params![past + offset, line.id]).unwrap();
    }
    for i in 0..super::MESSAGES { say(&format!("Senare händelse nummer {i}")); }
    let q = say("How frequently should we water the greenhouse tomatoes?");
    let includes = |m: &Message| read(&s, &chat).unwrap().nodes.iter().any(|n| n.source.as_ref() == Some(&m.id));
    assert!(!includes(&old));
    assert!(message_uses(&s, &chat).is_empty());
    let context = before_message(&s, &anton, Turn {
        inbox: std::slice::from_ref(&q), resuming: true, handoff: None, learned: true,
    });
    assert!(context.contains(&reply.text), "{context}");
    assert!(!context.contains(&other.text), "{context}");
    assert_eq!(message_uses(&s, &chat), [(old.id.clone(), q.id)]);
    assert!(includes(&old));
    assert!(!includes(&other));
    s.conn().execute("INSERT INTO owner_lesson_messages(message_id,lesson_id,forgotten) VALUES(?1,'',1)",
        [&old.id]).unwrap();
    assert!(!includes(&old));
    assert!(message_uses(&s, &chat).is_empty());
}

#[test]
fn a_recalled_message_points_to_the_request_that_selected_it() {
    use crate::brain::{before_message, Given, Turn};
    let s = setup();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    let say = |line: &str| s.post_display_message(ID, USER, NAME, line).unwrap();
    let passage = say("Båten ligger vid brygga fyra");
    // Outside the continuing session's recent messages but still on the map.
    let follow_up = say("Annat ämne nummer 0");
    for i in 1..30 { say(&format!("Annat ämne nummer {i}")); }
    let question = say("Var ligger båten?");
    let chat = direct(ID);
    assert!(message_uses(&s, &chat).is_empty());
    let context = before_message(&s, &anton, Turn {
        inbox: std::slice::from_ref(&question), resuming: true, handoff: None, learned: true,
    });
    assert!(context.contains("brygga fyra"), "{context}");
    let stored = s.read_meta(&Given::key(&anton)).unwrap().unwrap();
    let (inbox, now, _): (Vec<String>, Vec<String>, Vec<String>) = serde_json::from_str(&stored).unwrap();
    assert_eq!(inbox, [question.id.clone()]);
    assert!(context.contains(&follow_up.text), "{context}");
    assert_eq!(now, [format!("m:{}", passage.id), format!("m:{}", follow_up.id)]);
    say(&question.text); // A later identical question has no saved selection.
    assert_eq!(message_uses(&s, &chat), [(passage.id, question.id.clone()), (follow_up.id, question.id)]);
    assert_eq!(s.read_meta(&Given::key(&anton)).unwrap(), Some(stored));
}

fn message_uses(s: &Store, chat: &Chat) -> Vec<(String, String)> {
    let g = read(s, chat).unwrap();
    g.edges.iter().filter(|e| e.relation == Relation::Used && g.nodes[e.a].kind == Kind::Message).map(|e| {
        let (source, request) = (&g.nodes[e.a], &g.nodes[e.b]);
        assert_eq!(request.kind, Kind::Message);
        assert_eq!(request.from.as_deref(), Some(USER));
        (source.source.clone().unwrap(), request.source.clone().unwrap())
    }).collect()
}

#[test]
fn only_this_members_current_visible_passages_count_and_forgotten_sources_disappear() {
    use crate::brain::Given;
    let s = setup();
    let dev = s.member_by_name("atlas", "dev").unwrap().unwrap();
    let chief = s.lead("atlas").unwrap();
    let chat = project("dev");
    let selected = s.post_display_message("atlas", USER, "dev", "Skriv alltid datum i rapporter").unwrap();
    taught::observe(&s, &dev, std::slice::from_ref(&selected)).unwrap();
    let lesson = taught::list(&s, "atlas").unwrap().remove(0);
    let earlier = s.post_display_message("atlas", "dev", USER, "Datum i föregående rapport").unwrap();
    let other_tab = s.post_display_message("atlas", USER, "chief", "Datum i chefens rapport").unwrap();
    let private = s.post_display_message(ID, USER, NAME, "Datum i min egen rapport").unwrap();
    let question = s.post_display_message("atlas", USER, "dev", "Vilket datum står i rapporten?").unwrap();
    let save = |member: &Member, source: &Message, target: &Message| {
        Given {
            inbox: vec![target.id.clone()],
            now: vec![format!("m:{}", source.id)],
            earlier: [format!("m:{}", earlier.id)].into_iter().collect(),
        }.save(&s, member, true).unwrap();
    };
    save(&chief, &selected, &question);
    assert!(message_uses(&s, &chat).is_empty(), "another member's receipt");
    for hidden in [&other_tab, &private] {
        save(&dev, hidden, &question);
        assert!(message_uses(&s, &chat).is_empty(), "wrong tab or team, or an earlier passage");
    }
    save(&dev, &selected, &earlier);
    assert!(message_uses(&s, &chat).is_empty(), "a reply is not an owner request");
    save(&dev, &selected, &question);
    assert_eq!(message_uses(&s, &chat), [(selected.id.clone(), question.id.clone())]);
    taught::forget(&s, &lesson).unwrap();
    assert!(message_uses(&s, &chat).is_empty());
}

#[test]
fn use_requires_a_record_for_a_visible_request_and_forgetting_removes_the_source() {
    let s = setup();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    let rule = s.post_display_message(ID, USER, NAME, "Skriv alltid datum i rapporter").unwrap();
    taught::observe(&s, &anton, std::slice::from_ref(&rule)).unwrap();
    let lesson = taught::list(&s, ID).unwrap().remove(0);
    let used = s.post_display_message(ID, USER, NAME, "Skriv en rapport om sjöfarten").unwrap();
    s.post_display_message(ID, USER, NAME, &used.text).unwrap();
    let chat = direct(ID);
    assert!(!read(&s, &chat).unwrap().edges.iter().any(|e| e.relation == Relation::Used));
    taught::used(&s, &anton, std::slice::from_ref(&used), &[(lesson.id.clone(), true)]).unwrap();
    let graph = read(&s, &chat).unwrap();
    let uses: Vec<_> = graph.edges.iter().filter(|e| e.relation == Relation::Used).collect();
    assert_eq!(uses.len(), 1);
    assert_eq!(graph.nodes[uses[0].a].kind, Kind::Rule);
    assert_eq!(graph.nodes[uses[0].b].source.as_ref(), Some(&used.id));
    taught::forget(&s, &lesson).unwrap();
    let after = read(&s, &chat).unwrap();
    assert!(after.nodes.iter().all(|n| n.kind == Kind::Message && n.source.as_ref() != Some(&rule.id)));
    assert!(!after.edges.iter().any(|e| matches!(e.relation, Relation::Source | Relation::Used)));
}

#[test]
fn repeated_sources_require_an_explicit_link_and_a_current_instruction_in_this_tab() {
    let s = setup();
    let say = |name| {
        let reader = s.member_by_name("atlas", name).unwrap().unwrap();
        let msg = s.post_display_message("atlas", USER, name, "Skriv alltid datum i rapporter").unwrap();
        taught::observe(&s, &reader, std::slice::from_ref(&msg)).unwrap();
        msg
    };
    let first = say("dev");
    let again = say("dev");
    say("chief");
    s.post_display_message("atlas", USER, "dev", &first.text).unwrap();
    let check = |count| {
        let g = read(&s, &project("dev")).unwrap();
        let sources: Vec<_> = g.edges.iter().filter(|e| e.relation == Relation::Source)
            .map(|e| g.nodes[e.b].source.as_ref().unwrap()).collect();
        assert_eq!(sources.len(), count, "{g:?}");
        if count > 0 { assert!(sources.contains(&&first.id)); }
        if count > 1 { assert!(sources.contains(&&again.id)); }
    };
    check(2);
    assert!(read(&s, &project("chief")).unwrap().nodes.iter().all(|n| n.kind != Kind::Rule));
    s.edit_user_message("atlas", &again.id, &again.text, "Annat ämne").unwrap();
    check(1);
    s.edit_user_message("atlas", &first.id, &first.text, "Bara en vanlig fråga").unwrap();
    check(0);
    assert!(read(&s, &project("dev")).unwrap().nodes.iter().all(|n| n.kind != Kind::Rule));
}

#[test]
fn editing_the_first_rule_keeps_only_the_linked_repeat_in_its_own_tab() {
    let s = setup();
    let say = |name| {
        let reader = s.member_by_name("atlas", name).unwrap().unwrap();
        let msg = s.post_display_message("atlas", USER, name, "Skriv alltid datum i rapporter").unwrap();
        taught::observe(&s, &reader, std::slice::from_ref(&msg)).unwrap();
        msg
    };
    let first = say("dev");
    let other = say("chief");
    let repeat = say("dev");
    // Same words without a stored link cannot serve as a fallback either.
    s.post_display_message("atlas", USER, "dev", &first.text).unwrap();
    let lesson = taught::list(&s, "atlas").unwrap().remove(0);
    assert_eq!(lesson.source_message_id.as_ref(), Some(&first.id));
    s.edit_user_message("atlas", &first.id, &first.text, "Hur går det med ritningen?").unwrap();
    let g = read(&s, &project("dev")).unwrap();
    assert!(g.nodes.iter().all(|n| n.source.as_ref() != Some(&other.id)));
    let rules: Vec<_> = g.nodes.iter().filter(|n| n.kind == Kind::Rule).collect();
    assert_eq!(rules.len(), 1, "{g:?}");
    assert_eq!(rules[0].id, format!("l:{}", lesson.id));
    assert_eq!(rules[0].source.as_ref(), Some(&repeat.id));
    let sources: Vec<_> = g.edges.iter().filter(|e| e.relation == Relation::Source)
        .map(|e| (&g.nodes[e.a].id, g.nodes[e.b].source.as_ref())).collect();
    assert_eq!(sources, [(&rules[0].id, Some(&repeat.id))]);

    s.edit_user_message("atlas", &repeat.id, &repeat.text, "Hur går det med kartan?").unwrap();
    let after = read(&s, &project("dev")).unwrap();
    assert!(after.nodes.iter().all(|n| n.kind != Kind::Rule && n.source.as_ref() != Some(&other.id)), "{after:?}");
    assert!(after.edges.iter().all(|e| e.relation != Relation::Source));
}

#[test]
fn replacing_a_private_quote_in_the_same_message_keeps_its_source_until_forgotten() {
    let s = setup();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    let graph = || read(&s, &direct(ID)).unwrap();
    // An owner's correction also supersedes a note, but no longer quotes its source.
    let old = s.post_display_message(ID, USER, NAME, "Min favorit är hjortronsylt").unwrap();
    let note = private::add_from_anton(&s, &anton, &old.text, &old.id, None).unwrap();
    let edited = private::correct(&s, &note, "Min favorit är lingonsylt").unwrap();
    assert_eq!(edited.supersedes.as_ref(), Some(&note.id));
    assert!(edited.source_message_id.is_none());
    assert!(graph().nodes.is_empty());

    let msg = s.post_display_message(ID, USER, NAME, "Jag brukar paddla vid Björkudden").unwrap();
    let short = private::add_from_anton(&s, &anton, "paddla vid Björkudden", &msg.id, None).unwrap();
    let full = private::add_from_anton(&s, &anton, &msg.text, &msg.id, Some(&short.text)).unwrap();
    assert_eq!(full.supersedes.as_ref(), Some(&short.id));
    assert_eq!(full.source_message_id.as_ref(), Some(&msg.id));
    let g = graph();
    assert_eq!(g.nodes.len(), 2, "{g:?}");
    let saved = g.nodes.iter().position(|n| n.kind == Kind::Private && n.id == format!("p:{}", full.id)).unwrap();
    let source = g.nodes.iter().position(|n| n.kind == Kind::Message && n.source.as_ref() == Some(&msg.id)).unwrap();
    assert_eq!(g.nodes[saved].source.as_ref(), Some(&msg.id));
    assert!(g.edges.iter().any(|e| e.a == saved && e.b == source && e.relation == Relation::Source));
    private::forget(&s, &full).unwrap();
    assert!(graph().nodes.is_empty(), "forgetting the replacement must hide its source too");
}

#[test]
fn private_quotes_are_not_recovered_from_an_edited_or_readdressed_message() {
    let s = setup();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    let m = s.post_display_message(ID, USER, NAME, "Min favorit är hjortronsylt").unwrap();
    private::add_from_anton(&s, &anton, "Min favorit är hjortronsylt", &m.id, None).unwrap();
    let graph = || read(&s, &direct(ID)).unwrap();
    assert!(graph().nodes.iter().any(|n| n.kind == Kind::Private));
    s.edit_user_message(ID, &m.id, &m.text, "Jag har ändrat mig").unwrap();
    assert!(graph().nodes.iter().all(|n| !n.text.contains("hjortronsylt")));
    s.conn().execute("UPDATE messages SET team_id='atlas',recipient='dev',text=?1 WHERE id=?2", [&m.text, &m.id]).unwrap();
    assert!(read(&s, &project("dev")).unwrap().nodes.is_empty());
}

#[test]
fn a_verdict_must_not_repeat_a_question_from_another_tab() {
    let s = setup();
    let dev = s.member_by_name("atlas", "dev").unwrap().unwrap();
    for (to, question) in [("chief", "Skrivaren skriver bara ut tomma sidor"), ("dev", "Skärmen visar bara svarta rutor")] {
        s.post_display_message("atlas", USER, to, question).unwrap();
        s.post_display_message("atlas", "dev", USER, "Prova igen").unwrap();
        let reaction = s.post_display_message("atlas", USER, "dev", "Det funkar fortfarande inte").unwrap();
        taught::observe(&s, &dev, &[reaction]).unwrap();
    }
    let g = read(&s, &project("dev")).unwrap();
    assert!(!g.nodes.iter().any(|n| n.text.contains("Skrivaren")));
    assert!(g.nodes.iter().any(|n| n.kind == Kind::Failed && n.text.contains("Skärmen")), "{g:?}");
    let answers: Vec<_> = g.edges.iter().filter(|e| e.relation == Relation::Feedback).collect();
    assert_eq!(answers.len(), 1);
    let edge = answers[0];
    let lesson = taught::list(&s, "atlas").unwrap().into_iter().find(|l| l.text.contains("Skärmen")).unwrap();
    assert_eq!(g.nodes[edge.a].kind, Kind::Failed);
    assert_eq!(g.nodes[edge.b].source, lesson.about_message_id);
    s.edit_user_message("atlas", lesson.source_message_id.as_deref().unwrap(), "Det funkar fortfarande inte", "Nu funkar det").unwrap();
    assert!(!read(&s, &project("dev")).unwrap().edges.iter().any(|e| e.relation == Relation::Feedback));
}

#[test]
fn changing_or_deleting_the_question_cannot_move_a_verdict_to_another_tab() {
    let s = setup();
    let dev = s.member_by_name("atlas", "dev").unwrap().unwrap();
    s.post_display_message("atlas", USER, "dev", "Vilken modell har skärmen?").unwrap();
    let original = s.post_display_message("atlas", USER, "chief", "Skrivaren skriver bara ut tomma sidor").unwrap();
    s.post_display_message("atlas", "dev", USER, "Prova igen").unwrap();
    let reaction = s.post_display_message("atlas", USER, "dev", "Perfekt, nu funkar det!").unwrap();
    taught::observe(&s, &dev, &[reaction]).unwrap();
    assert!(taught::list(&s, "atlas").unwrap().iter().any(|l| l.kind == taught::Kind::Worked && l.text == original.text));
    let check = || {
        let g = read(&s, &project("dev")).unwrap();
        assert!(g.nodes.iter().all(|n| n.kind != Kind::Worked && !n.text.contains("Skrivaren")), "{g:?}");
    };
    check();
    s.conn().execute("UPDATE messages SET recipient='dev',text='En ändrad fråga om musen' WHERE id=?1", [&original.id]).unwrap();
    check();
    s.conn().execute("DELETE FROM messages WHERE id=?1", [&original.id]).unwrap();
    check();
}

#[test]
fn text_is_bounded_only_after_checking_the_entire_message() {
    let s = setup();
    let long = "Årets budget för reparationer. ".repeat(120);
    let clean = s.post_display_message(ID, USER, NAME, &long).unwrap();
    let hidden = s.post_display_message(ID, USER, NAME, &format!("{long} portkod 4711")).unwrap();
    share(&s, ID, &hidden, "En anteckning med dold källa");
    let oversized = s.post_display_message(ID, USER, NAME, &long.repeat(12)).unwrap();
    share(&s, ID, &oversized, "En anteckning från en för stor källa");
    let g = read(&s, &direct(ID)).unwrap();
    assert_eq!(g.nodes.len(), 1);
    assert_eq!(g.nodes[0].source.as_ref(), Some(&clean.id));
    assert!(g.nodes[0].text.chars().count() <= 1_001 && g.nodes[0].text.ends_with('…'));
}

#[test]
fn hidden_messages_cannot_lend_their_identity_to_a_note() {
    let s = setup();
    let secret = s.post_display_message(ID, USER, NAME, "Lösenordet är sommarkatt").unwrap();
    share(&s, ID, &secret, "Hemlig källa");
    s.post_display_message(ID, USER, "Claude", "Importerad historik").unwrap();
    s.post_display_message(ID, "discord", NAME, "Utanför chatten").unwrap();
    s.post_display_message(ID, NAME, "internal", "Internt meddelande").unwrap();
    let visible = s.post_display_message(ID, USER, NAME, "En synlig fråga").unwrap();
    share(&s, ID, &visible, "portkod 4711");
    let g = read(&s, &direct(ID)).unwrap();
    assert_eq!(g.nodes.len(), 1, "{g:?}");
    assert_eq!(g.nodes[0].source.as_ref(), Some(&visible.id));
}

#[test]
fn history_search_finds_a_long_passage_without_promoting_it_to_a_note() {
    let s = setup();
    let chat = direct(ID);
    let before = "İ Årets skärgårdsresa 🌊 ".repeat(110);
    let after = "Därefter går vi längs stranden. ".repeat(50);
    let line = format!("{before}Örnsköldsvik, kaj nummer sju. {after}Sedan tar vi båten.");
    let answer = s.post_display_message(ID, NAME, USER, &line).unwrap();
    assert_eq!(s.message(&answer.id).unwrap().unwrap().text, line);
    let search = || super::read_matching(&s, &chat, " öRNSKÖLDSVIK, KAJ ").unwrap();
    let check = || {
        let hits: Vec<_> = search().nodes.into_iter().filter(|n| n.text.contains("Örnsköldsvik, kaj")).collect();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, Kind::Message);
        assert_eq!(hits[0].source.as_ref(), Some(&answer.id));
        assert_eq!(hits[0].from.as_deref(), Some(NAME));
        assert!(hits[0].text.starts_with('…') && hits[0].text.ends_with('…'));
        assert!(hits[0].text.chars().take(58).collect::<String>().contains("Örnsköldsvik, kaj"));
        assert!(hits[0].text.chars().count() <= super::PREVIEW_CHARS + 2);
    };
    assert!(!read(&s, &chat).unwrap().nodes[0].text.contains("Örnsköldsvik"));
    check();
    for i in 0..300 { s.post_display_message(ID, USER, NAME, &format!("En senare händelse nummer {i}")).unwrap(); }
    let normal = read(&s, &chat).unwrap();
    assert_eq!(normal.nodes.len(), super::MESSAGES);
    check();
    assert_eq!(search().nodes.len(), normal.nodes.len() + 1);
    assert_eq!(s.message(&answer.id).unwrap().unwrap().text, line);
    assert_eq!(read(&s, &chat).unwrap(), normal);
}

#[test]
fn history_search_checks_the_full_source_in_the_selected_chat_and_limits_results() {
    let s = setup();
    let chat = project("dev");
    let mark = "Lodjursspåret";
    let send = |to: &str, body: &str| s.post_display_message("atlas", USER, to, body).unwrap();
    let mut matching = Vec::new();
    for i in 0..40 { matching.push(send("dev", &format!("{mark} genom skogen nummer {i}"))); }
    send("chief", &format!("{mark} i en annan flik"));
    send("dev", &format!("{mark} {}portkod 4711", "fler ord ".repeat(200)));
    let saved = send("dev", &format!("{mark} på annan mark"));
    share(&s, "atlas", &saved, "Andra vägar över fjället");
    let note = memory::all(&s).unwrap().remove(0);
    assert!(memory::forget_id(&s, &note.id).unwrap());
    for i in 0..80 { send("dev", &format!("Senare fråga nummer {i}")); }
    let graph = super::read_matching(&s, &chat, mark).unwrap();
    let ids: std::collections::HashSet<_> = graph.nodes.iter().filter(|n| n.text.contains(mark))
        .map(|n| n.source.clone().unwrap()).collect();
    let expected = matching.iter().rev().take(super::EXTRA_MATCHES).map(|m| m.id.clone()).collect();
    assert_eq!(ids, expected);
    assert_eq!(graph.nodes.len(), super::MESSAGES + super::EXTRA_MATCHES);
}

#[test]
fn matching_keeps_the_live_window_and_rechecks_old_sources() {
    let s = setup();
    let chat = direct(ID);
    let save = |team: &str, body: &str| {
        let member = s.member_by_name(team, NAME).unwrap().unwrap();
        let msg = s.post_display_message(team, USER, NAME, body).unwrap();
        private::add_from_anton(&s, &member, body, &msg.id, None).unwrap()
    };
    let old = save(ID, "Båtplatsen ligger i Örnsköldsvik");
    save("anton-direct-two", "Örnsköldsvik i en annan tråd");
    // Keep the timestamps of the older and newer notes unambiguous.
    s.conn().execute("UPDATE anton_notes SET updated_at=1 WHERE id=?1", [&old.id]).unwrap();
    for i in 0..70 { save(ID, &format!("En senare instruktion nummer {i}")); }
    let current = read(&s, &chat).unwrap();
    assert_eq!(current.nodes.iter().filter(|n| n.kind == Kind::Private).count(), super::RECENT_NOTES);
    assert_eq!(super::read_matching(&s, &chat, "  ").unwrap(), current);
    let search = || super::read_matching(&s, &chat, "  öRNSKÖLDSVIK ").unwrap();
    let graph = search();
    assert_eq!(graph.nodes.len(), current.nodes.len() + 1);
    assert!(current.nodes.iter().all(|n| graph.nodes.contains(n)));
    assert_eq!(graph.nodes.last().unwrap().text, old.text);
    let old = private::all(&s).unwrap().into_iter().find(|n| n.id == old.id).unwrap();
    private::forget(&s, &old).unwrap();
    assert_eq!(search(), current);
}

#[test]
fn an_old_source_survives_the_message_window_and_edits_refresh_without_a_new_message() {
    let s = setup();
    let m = s.post_display_message(ID, USER, NAME, "Var är mötet?").unwrap();
    share(&s, ID, &m, "Mötet är i Malmö");
    let note = memory::all(&s).unwrap().remove(0);
    for i in 0..75 { s.post_display_message(ID, USER, NAME, &format!("En senare fråga nummer {i}")).unwrap(); }
    let revision = s.chat_revision(ID).unwrap();
    assert!(memory::correct(&s, &note.id, "Mötet är i Stockholm", USER).unwrap());
    assert!(memory::pin(&s, &note.id, true).unwrap());
    let chat = direct(ID);
    let graph = read(&s, &chat).unwrap();
    assert_eq!(graph, read(&s, &chat).unwrap());
    assert!(graph.nodes.windows(2).all(|pair| pair[0].at >= pair[1].at));
    assert_eq!(graph.nodes.iter().filter(|n| n.kind == Kind::Message).count(), 64);
    let saved = graph.nodes.iter().find(|n| n.kind == Kind::Shared).unwrap();
    assert_eq!(saved.source.as_ref(), Some(&m.id));
    assert_eq!(saved.text, "Mötet är i Stockholm");
    assert!(saved.pinned);
    assert!(memory::forget_id(&s, &note.id).unwrap());
    assert!(read(&s, &chat).unwrap().nodes.iter().all(|n| n.kind == Kind::Message));
    assert_eq!(s.chat_revision(ID).unwrap(), revision);
}
