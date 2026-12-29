use super::*;
use egui::pos2;
use egui_kittest::Harness;

#[test]
fn an_agents_line_gets_the_picture_of_what_it_does() {
    for (line, scene) in [
        ("Tänker", Scene::Think), ("", Scene::Think), ("Läser: src/main.rs", Scene::Read), ("Ändrar: src/main.rs", Scene::Edit),
        ("Söker: frame", Scene::Search), ("Söker på webben: däck", Scene::Web), ("Kör kommando: cargo test -p net", Scene::Test),
        ("Kör kommando: cargo build", Scene::Build), ("Kör kommando: git status", Scene::Git), ("Kör kommando", Scene::Run),
        ("Skickar meddelande: engine", Scene::Send), ("Uppdaterar uppgift", Scene::Plan), ("apply_patch: src/main.rs", Scene::Edit),
        ("Jag har hittat felet i nätkoden", Scene::Write), ("some_tool", Scene::Run),
    ] {
        assert_eq!(Scene::of_activity(line), scene, "{line}");
    }
}

/// Every tool the supervisor has words for has a picture of its own kind, never "writes an answer".
#[test]
fn every_kind_of_step_has_a_picture() {
    use turn::What::*;
    for what in [Read, Edit, Search, Web, Page, Test, Build, Git, Run, Thread, Team, Message, Plan, Status, Notes, Helper, Other] {
        let scene = Scene::of(what.id());
        assert!(!matches!(scene, Scene::Think | Scene::Write | Scene::Wait), "{what:?} looks like {scene:?}");
    }
    for tool in ["Bash", "Read", "Edit", "Grep", "send_message", "create_task", "update_task", "comment_task", "get_task", "WebSearch", "list_tasks",
        "list_team", "send_to_team", "report_to_anton", "start_team", "start_thread", "notify_owner", "remind_owner", "remember", "claim_task", "git", "jarvis_health"] {
        let line = jarvis_core::supervisor::friendly_tool(tool);
        assert!(!matches!(Scene::of_activity(&line), Scene::Think | Scene::Write), "{tool}: {line}");
    }
}

/// The phone draws the same pictures, and has one for everything it can be sent.
#[test]
fn the_phone_has_the_same_pictures() {
    let page = include_str!("../../mobile/scenes.js");
    let kinds = page.split_once("const KINDS = {").unwrap().1.split_once("};").unwrap().0;
    for scene in Scene::ALL {
        assert!(kinds.contains(&format!("{}:[", scene.id())), "{scene:?} has no picture on the phone");
        assert!(page.contains(&format!("\n  {}(", scene.id())), "{scene:?} is not drawn on the phone");
    }
    use turn::What::*;
    for what in [Read, Edit, Search, Web, Page, Test, Build, Git, Run, Thread, Team, Message, Plan, Status, Notes, Helper, Other] {
        assert!(kinds.contains(&format!("'{}'", what.id())), "{what:?} has no picture on the phone");
    }
}

/// Everything that is painted, as text: the same drawing gives the same text.
fn painted(scene: Scene, t: f32, reduced: bool) -> (String, Rect) {
    let mut h = Harness::builder().with_size(vec2(200.0, 160.0)).with_context_setup(theme::install).build_ui(move |ui| {
        motion::set_forced(reduced);
        draw(ui.painter(), pos2(100.0, 80.0), 1.0, scene, t);
    });
    h.step();
    motion::set_forced(false);
    let mut bounds = Rect::NOTHING;
    let mut text = String::new();
    for s in h.output().shapes.iter().filter(|s| !matches!(s.shape, Shape::Noop)) {
        let r = s.shape.visual_bounding_rect().intersect(s.clip_rect);
        if r.is_positive() && !matches!(&s.shape, Shape::Rect(r) if r.fill == pal().page) { bounds = bounds.union(r); }
        text.push_str(&format!("{:?}", s.shape));
    }
    (text, bounds)
}

#[test]
fn pictures_move_stay_in_their_box_and_stand_still_when_asked() {
    for scene in Scene::ALL {
        for t in [0.0, 0.4, 1.3, 1.95, 2.2, 3.4, 7.9, 61.0, 3599.0] {
            let (_, bounds) = painted(scene, t, false);
            let room = Rect::from_center_size(pos2(100.0, 80.0), BOX + vec2(12.0, 12.0));
            assert!(!bounds.is_positive() || room.contains_rect(bounds), "{scene:?} at {t} reaches {bounds:?}");
        }
        assert_eq!(painted(scene, 0.7, true).0, painted(scene, 5.1, true).0, "{scene:?} moves although less motion was asked for");
        if scene.moves() && scene != Scene::Think {
            assert_ne!(painted(scene, 0.7, false).0, painted(scene, 1.1, false).0, "{scene:?} stands still");
        }
    }
}
