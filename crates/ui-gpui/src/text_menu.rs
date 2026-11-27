//! The same compact edit menu for the desktop's text controls.

use gpui_kit::{
    base::input::{InputBaseState, InputModeKind},
    component::{
        input::{
            Copy, Cut, Editor, EditorState, Input, InputState, Paste, SelectAll, Textarea,
            TextareaState,
        },
        menu::{ContextMenuExt as _, PopupMenuItem},
    },
    *,
};

pub(super) fn input(
    state: &Entity<InputState>,
    configure: impl FnOnce(Input) -> Input,
) -> impl IntoElement {
    field_menu(
        state,
        configure(Input::new(state)).context_menu(|menu, _, _| menu),
        false,
    )
}

pub(super) fn textarea(
    state: &Entity<TextareaState>,
    configure: impl FnOnce(Textarea) -> Textarea,
) -> impl IntoElement {
    field_menu(
        state,
        configure(Textarea::new(state)).context_menu(|menu, _, _| menu),
        false,
    )
}

pub(super) fn editor(
    state: &Entity<EditorState>,
    configure: impl FnOnce(Editor) -> Editor,
) -> impl IntoElement {
    field_menu(
        state,
        configure(Editor::new(state)).context_menu(|menu, _, _| menu),
        false,
    )
}

pub(super) fn value_preview(
    state: &Entity<EditorState>,
    configure: impl FnOnce(Editor) -> Editor,
) -> impl IntoElement {
    field_menu(
        state,
        configure(Editor::new(state))
            .readonly(true)
            .context_menu(|menu, _, _| menu),
        true,
    )
}

fn field_menu<M: InputModeKind>(
    state: &Entity<InputBaseState<M>>,
    input: impl IntoElement,
    copy_value: bool,
) -> impl IntoElement {
    let state = state.clone();
    // Leave right-click handling enabled on the field so it can position the
    // caret or preserve the selection. Its empty native menu draws nothing;
    // the wrapper opens the same themed popup used by the Value diff.
    div()
        .id(("text-context-menu", state.entity_id()))
        .min_w_0()
        .flex()
        .child(input)
        .context_menu(move |menu, _, cx| {
            let field = state.read(cx);
            let capabilities = field.context_menu_capabilities();
            if capabilities.is_disabled() {
                return menu;
            }
            let can_copy = field.is_copyable();
            let mut menu = menu.action_context(field.focus_handle(cx));
            if capabilities.is_editable() {
                menu = menu.menu_with_enable("Cut", Box::new(Cut), can_copy);
            }
            menu = menu.menu_with_enable("Copy", Box::new(Copy), can_copy);
            if capabilities.is_editable() {
                menu = menu.menu("Paste", Box::new(Paste)).separator();
            }
            menu = menu.menu("Select All", Box::new(SelectAll));
            if copy_value {
                menu = menu.separator().item(copy_value_item(field.value()));
            }
            menu
        })
}

pub(super) fn copy_value_item(preview: SharedString) -> PopupMenuItem {
    PopupMenuItem::new("Copy value").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(preview.to_string()));
    })
}
