use re_sdk_types::encodings::Utf8;
use re_ui::Size;
use re_ui::syntax_highlighting::SyntaxHighlightedBuilder;
use re_ui::text_edit::ReTextEdit;
use re_viewer_context::{MaybeMutRef, UiLayout};

/// Generic singleline string editor.
pub fn edit_singleline_string(
    _ctx: &re_viewer_context::AppContext<'_>,
    ui: &mut egui::Ui,
    value: &mut MaybeMutRef<'_, impl std::ops::DerefMut<Target = Utf8>>,
) -> egui::Response {
    let mut value: MaybeMutRef<'_, Utf8> = match value {
        MaybeMutRef::Ref(value) => MaybeMutRef::Ref(value),
        MaybeMutRef::MutRef(value) => MaybeMutRef::MutRef(value),
    };
    edit_singleline_string_impl(ui, &mut value, false)
}

/// Non monomorphized implementation of [`edit_singleline_string`].
fn edit_singleline_string_impl(
    ui: &mut egui::Ui,
    value: &mut MaybeMutRef<'_, Utf8>,
    is_password: bool,
) -> egui::Response {
    if let Some(value) = value.as_mut() {
        let mut edit_name = value.to_string();
        let response = egui::TextEdit::singleline(&mut edit_name)
            .password(is_password)
            .show(ui)
            .response;
        *value = edit_name.into();
        response.response
    } else {
        UiLayout::List.data_label(ui, SyntaxHighlightedBuilder::new().with_string_value(value))
    }
}

/// Singleline string editor that only changes the value when the user presses Enter or clicks
/// elsewhere. Escape discards the edit.
///
/// Use it where every change has a cost, such as a URL that is loaded when it changes.
pub fn edit_singleline_string_on_commit(
    _ctx: &re_viewer_context::AppContext<'_>,
    ui: &mut egui::Ui,
    value: &mut MaybeMutRef<'_, impl std::ops::DerefMut<Target = Utf8>>,
) -> egui::Response {
    let mut value: MaybeMutRef<'_, Utf8> = match value {
        MaybeMutRef::Ref(value) => MaybeMutRef::Ref(value),
        MaybeMutRef::MutRef(value) => MaybeMutRef::MutRef(value),
    };
    edit_singleline_string_on_commit_impl(ui, &mut value)
}

/// Non monomorphized implementation of [`edit_singleline_string_on_commit`].
fn edit_singleline_string_on_commit_impl(
    ui: &mut egui::Ui,
    value: &mut MaybeMutRef<'_, Utf8>,
) -> egui::Response {
    let Some(value) = value.as_mut() else {
        return UiLayout::List
            .data_label(ui, SyntaxHighlightedBuilder::new().with_string_value(value));
    };

    // What the user typed lives here until it is committed. Until the user types, the field
    // shows the value, which may change while the field has focus.
    let id = ui.next_auto_id();
    let draft_id = id.with("draft");
    let draft = ui.data(|data| data.get_temp::<String>(draft_id));
    let mut edited = draft.is_some();
    let mut text = draft.unwrap_or_else(|| value.to_string());

    let mut response = egui::TextEdit::singleline(&mut text)
        .id(id)
        .show(ui)
        .response
        .response;
    edited |= response.changed();
    response.flags.set(egui::response::Flags::CHANGED, false);

    if response.has_focus() {
        if edited {
            ui.data_mut(|data| data.insert_temp(draft_id, text));
        }
    } else {
        ui.data_mut(|data| data.remove::<String>(draft_id));
        let discarded = ui.input(|input| input.key_pressed(egui::Key::Escape));
        if response.lost_focus() && edited && !discarded && text != value.as_str() {
            *value = text.into();
            response.mark_changed();
        }
    }
    response
}

/// Generic multiline string editor.
pub fn edit_multiline_string(
    _ctx: &re_viewer_context::AppContext<'_>,
    ui: &mut egui::Ui,
    value: &mut MaybeMutRef<'_, impl std::ops::DerefMut<Target = Utf8>>,
) -> egui::Response {
    let mut value: MaybeMutRef<'_, Utf8> = match value {
        MaybeMutRef::Ref(value) => MaybeMutRef::Ref(value),
        MaybeMutRef::MutRef(value) => MaybeMutRef::MutRef(value),
    };
    edit_multiline_string_impl(ui, &mut value)
}

/// Non monomorphized implementation of [`edit_multiline_string`].
fn edit_multiline_string_impl(
    ui: &mut egui::Ui,
    value: &mut MaybeMutRef<'_, Utf8>,
) -> egui::Response {
    if let Some(value) = value.as_mut() {
        let mut edit_name = value.to_string();
        let response = ui.add(ReTextEdit::multiline(&mut edit_name).size(Size::Tiny));
        *value = edit_name.into();
        response
    } else {
        UiLayout::SelectionPanel
            .data_label(ui, SyntaxHighlightedBuilder::new().with_string_value(value))
    }
}

#[cfg(test)]
mod tests {
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;

    /// The value, and how many times the editor reported a change.
    type State = (Utf8, usize);

    /// A harness with the editor, and a label to click to move the focus away.
    fn harness() -> Harness<'static, State> {
        // The registry names the editor in the viewer, so it is unnamed here.
        Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, (value, changes): &mut State| {
                    let response =
                        edit_singleline_string_on_commit_impl(ui, &mut MaybeMutRef::MutRef(value));
                    if response.changed() {
                        *changes += 1;
                    }
                    ui.label("Elsewhere");
                },
                (Utf8::from("a"), 0),
            )
    }

    fn focus(harness: &mut Harness<'_, State>) {
        harness.get_by_role(Role::TextInput).focus();
        harness.run();
    }

    /// Types `text` at the end of the field.
    fn type_text(harness: &mut Harness<'_, State>, text: &str) {
        focus(harness);
        harness.key_press(egui::Key::End);
        harness.get_by_role(Role::TextInput).type_text(text);
        harness.run();
    }

    fn click_elsewhere(harness: &mut Harness<'_, State>) {
        harness.get_by_label("Elsewhere").click();
        harness.run();
    }

    #[test]
    fn typing_changes_nothing_until_enter() {
        let mut harness = harness();
        type_text(&mut harness, "bc");
        assert_eq!(harness.state(), &(Utf8::from("a"), 0));

        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state(), &(Utf8::from("abc"), 1));
    }

    #[test]
    fn clicking_elsewhere_commits_the_edit() {
        let mut harness = harness();
        type_text(&mut harness, "bc");
        click_elsewhere(&mut harness);
        assert_eq!(harness.state(), &(Utf8::from("abc"), 1));
    }

    #[test]
    fn escape_discards_the_edit() {
        let mut harness = harness();
        type_text(&mut harness, "bc");
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert_eq!(harness.state(), &(Utf8::from("a"), 0));

        // The next edit starts from the value, not from the discarded text.
        type_text(&mut harness, "d");
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state(), &(Utf8::from("ad"), 1));
    }

    #[test]
    fn leaving_without_typing_keeps_a_value_that_changed_meanwhile() {
        let mut harness = harness();
        focus(&mut harness);
        harness.state_mut().0 = Utf8::from("b");
        harness.run();

        click_elsewhere(&mut harness);
        assert_eq!(harness.state(), &(Utf8::from("b"), 0));
    }
}
