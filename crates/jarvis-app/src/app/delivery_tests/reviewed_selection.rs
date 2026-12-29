//! The normal text and attachment delivery worker must consume the exact
//! in-memory crop that the owner chose, only after an explicit Send.
use super::*;
use crate::reviewed_png::{Preview, Selection};
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use jarvis_core::uploads;
use std::fs;

fn crop(directory: &std::path::Path) -> Arc<Selection> {
    let source = directory.join("unshared-name.png");
    let mut image = Vec::new();
    PngEncoder::new(&mut image).write_image(
        &[250, 1, 1, 37, 90, 201, 250, 1, 1], 3, 1, ExtendedColorType::Rgb8,
    ).unwrap();
    fs::write(&source, image).unwrap();
    let preview = Preview::open(&source).unwrap();
    fs::write(source, b"not what the owner saw").unwrap();
    Arc::new(preview.export(1..2, 0..1).unwrap())
}

#[test]
fn desktop_crop_dialog_replaces_the_attachment_with_the_dragged_area() {
    let mut chat = Conversation::new(false);
    let source = chat.directory.path().join("Private screenshot.PNG");
    // Four columns with separate colors. Only the two in the middle may leave.
    let row = [250, 1, 1, 37, 90, 201, 12, 200, 7, 250, 1, 1];
    let mut image = Vec::new();
    PngEncoder::new(&mut image).write_image(&row, 4, 1, ExtendedColorType::Rgb8).unwrap();
    fs::write(&source, image).unwrap();
    let h = &mut chat.window;
    h.state_mut().attachments.insert("home".into(), vec![source]);
    h.run_steps(4);
    h.get_by_label("Crop").click();
    let deadline = Instant::now() + Duration::from_secs(5);
    while h.query_by_label("Image preview").is_none() {
        assert!(Instant::now() < deadline, "the image never opened");
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(5));
    }
    h.run_steps(40);
    let area = h.get_by_label("Image preview").rect();
    let at = |x: f32| egui::pos2(area.left() + area.width() * x, area.center().y);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
    };
    // A height of one pixel is still selected by a level drag that crosses it.
    let (from, to) = (at(0.3) - egui::vec2(0.0, 2.0), at(0.7) + egui::vec2(0.0, 2.0));
    for event in [egui::Event::PointerMoved(from), button(from, true), egui::Event::PointerMoved(to), button(to, false)] {
        h.input_mut().events.push(event);
        h.step();
    }
    h.run_steps(2);
    assert!(h.query_by_label("2 × 1 px").is_some(), "the dialog did not show the selected size");
    h.get_by_label("Use selection").click();
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    assert!(h.state().attachments["home"].is_empty(), "the uncropped screenshot is still attached");
    assert!(h.query_by_label("\u{E39A} selection.png").is_some());
    let slot = egui::Id::unique(("reviewed-png", "home"));
    let crop = h.ctx.data(|d| d.get_temp::<Arc<Selection>>(slot)).unwrap();
    let pixels = image::load_from_memory(crop.bytes()).unwrap().into_rgb8();
    assert_eq!(pixels.into_raw(), row[3..9]);
}

#[test]
fn desktop_hands_off_only_the_selected_pixels_after_send() {
    let mut chat = Conversation::new(false);
    let id = chat.open_project();
    let key = format!("team-{id}");
    let directory = chat.directory.path();
    let approved = crop(directory);
    let ordinary = directory.join("notes.txt");
    fs::write(&ordinary, b"ordinary file").unwrap();
    let uploads = uploads::uploads_dir(directory, &id);
    let h = &mut chat.window;
    let slot = egui::Id::unique(("reviewed-png", key.as_str()));
    h.ctx.data_mut(|d| d.insert_temp(slot, approved.clone()));
    h.state_mut().attachments.insert(key.clone(), vec![ordinary]);
    h.state_mut().ui_for(&id).draft = "Inspect the area".into();
    h.run_steps(4);
    assert!(!uploads.exists(), "attaching a selection must not write it to the project");
    assert!(h.state().store.messages(&id, 10).unwrap().is_empty());
    h.get_by_label("Send \u{E396}").click();
    h.step();
    chat.wait_for_edit(&key);

    let h = &chat.window;
    let rows = h.state().store.messages(&id, 10).unwrap();
    assert_eq!(rows.len(), 1);
    let text = &rows[0].text;
    assert!(text.contains("notes.txt"));
    assert!(!text.contains("unshared-name"));
    assert!(text.contains("-selection.png"), "the reviewed crop was lost from the message");
    let files: Vec<_> = fs::read_dir(uploads).unwrap().map(|f| f.unwrap().path()).collect();
    assert_eq!(files.len(), 2);
    let copy = files.iter().find(|f| f.extension().is_some_and(|ext| ext == "png")).unwrap();
    assert_eq!(fs::read(copy).unwrap(), approved.bytes());
    let pixels = image::load_from_memory(&fs::read(copy).unwrap()).unwrap().into_rgb8();
    assert_eq!(pixels.dimensions(), (1, 1));
    assert_eq!(pixels.get_pixel(0, 0).0, [37, 90, 201]);
    assert!(h.ctx.data(|d| d.get_temp::<Arc<Selection>>(slot)).is_none());
}
