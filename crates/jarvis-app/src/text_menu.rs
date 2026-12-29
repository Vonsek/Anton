//! Right-click menu for every text field: Klipp ut, Kopiera, Klistra in, Markera allt.

use crate::language::tr;
use egui::text::CCursorRange;
use egui::widgets::text_edit::TextEditState;
use egui::{Response, TextBuffer};

/// Call right after adding a `TextEdit` to give it the right-click menu.
/// Returns the response, marked changed when the menu changed the text.
pub fn attach(response: Response, text: &mut String) -> Response {
    attach_menu(response, text, true)
}

/// Same menu for password and API-key fields, but without Kopiera or Klipp ut so the
/// secret can never be copied to the clipboard from here. Only Klistra in and Markera allt.
pub fn attach_secret(response: Response, text: &mut String) -> Response {
    attach_menu(response, text, false)
}

fn attach_menu(mut response: Response, text: &mut String, allow_copy: bool) -> Response {
    let id = response.id;
    let ctx = response.ctx.clone();
    let saved_id = id.with("context-selection");

    // A right-click moves the caret in egui, and opening the menu takes focus away from
    // the field. Both would drop the selection the owner right-clicked on. Keep it from
    // the previous frame so Kopiera and Klipp ut act on what was highlighted.
    let menu_open = response.context_menu_opened();
    let mut selected = TextEditState::load(&ctx, id).unwrap_or_default().cursor.char_range().filter(|r| !r.is_empty());
    if allow_copy && selected.is_none() && (response.secondary_clicked() || menu_open) {
        if let Some((range, snapshot)) = ctx.data(|d| d.get_temp::<(CCursorRange, String)>(saved_id)) {
            let chars = text.chars().count();
            let r = range.as_sorted_char_range();
            if snapshot == *text && r.start.0 <= r.end.0 && r.end.0 <= chars {
                let mut state = TextEditState::load(&ctx, id).unwrap_or_default();
                state.cursor.set_char_range(Some(range));
                state.store(&ctx, id);
                selected = Some(range);
            }
        }
    }

    let mut changed = false;
    response.context_menu(|ui| {
        let has_text = !text.is_empty();
        if allow_copy {
            if ui.add_enabled(selected.is_some(), egui::Button::new(tr("Klipp ut"))).clicked() {
                if let Some(range) = selected {
                    ui.ctx().copy_text(range.slice_str(text).to_owned());
                    let cursor = text.delete_selected(&range);
                    let mut st = TextEditState::load(ui.ctx(), id).unwrap_or_default();
                    st.cursor.set_char_range(Some(CCursorRange::one(cursor)));
                    st.store(ui.ctx(), id);
                    changed = true;
                }
                ui.close();
            }
            if ui.add_enabled(selected.is_some(), egui::Button::new(tr("Kopiera"))).clicked() {
                if let Some(range) = selected {
                    ui.ctx().copy_text(range.slice_str(text).to_owned());
                }
                ui.close();
            }
        }
        if ui.button(tr("Klistra in")).clicked() {
            ui.ctx().memory_mut(|m| m.request_focus(id));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ui.close();
        }
        if ui.add_enabled(has_text, egui::Button::new(tr("Markera allt"))).clicked() {
            let mut st = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            st.cursor.set_char_range(Some(CCursorRange::select_all_str(text)));
            st.store(ui.ctx(), id);
            ui.ctx().memory_mut(|m| m.request_focus(id));
            ui.close();
        }
    });
    if changed {
        response.mark_changed();
    }

    if allow_copy {
        // Remember the selection for the next right-click. The field can lose focus (and with it
        // the highlight) while the menu is open, so keep the last selection until the owner clicks
        // the field itself or the text changes.
        let now_state = TextEditState::load(&ctx, id).unwrap_or_default();
        let now_selection = now_state.cursor.char_range().filter(|r| !r.is_empty());
        let field_clicked = response.clicked() && !menu_open && !response.context_menu_opened();
        ctx.data_mut(|d| match now_selection {
            Some(range) => {
                d.insert_temp(saved_id, (range, text.clone()));
            }
            None if field_clicked => {
                d.remove_temp::<(CCursorRange, String)>(saved_id);
            }
            None => {}
        });
    }
    response
}
