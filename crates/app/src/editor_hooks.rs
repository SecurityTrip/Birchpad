//! The application's part in the editor (`birchpad_editor::EditorHooks`): macro recording,
//! links opened in the browser, the right-click menu, user defined languages, spelling, a
//! language server's diagnostics and completions, and Git's changes.

use birchpad_editor::{EditorHooks, EditorView};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{App, Context, WeakEntity, Window, div, prelude::*};

/// Gives the editor the application's hooks, and the buffers the user defined languages.
pub fn install(cx: &mut App) {
    cx.set_global(birchpad_editor::buffer::UserLanguages(
        crate::user_languages::for_file,
    ));
    cx.set_global(EditorHooks {
        ran: crate::macros::record,
        typed: crate::macros::record_typing,
        open_link,
        context_menu,
        user_language_style: crate::user_languages::style_of,
        misspelled: crate::spell_check::underlined,
        diagnostics: crate::language_servers::underlined,
        server_completion: crate::language_servers::server_completion,
        git_changes: crate::git::marks,
    });
}

fn open_link(url: String, cx: &mut App) {
    let _ = crate::file_commands::shell(crate::file_commands::Shell::Browse(url), cx);
}

/// The editor's right-click menu: `contextMenu.toml`, or the default, with what is wrong with
/// the file on top, and the commands plugins add to it at the bottom.
fn context_menu(
    menu: PopupMenu,
    view: &WeakEntity<EditorView>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (mut nodes, problem) = crate::context_menu::load(cx);
    nodes.extend(crate::context_menu::plugin_items(cx));
    let menu = match problem {
        Some(problem) => menu
            .item(PopupMenuItem::new(problem).disabled(true))
            .separator(),
        None => menu,
    };
    let menu = spelling_items(menu, view, cx);
    let menu = crate::git::editor_rollback_item(menu, view, cx);
    crate::context_menu::build(menu, &nodes, view, window, cx)
}

/// Suggestions and the personal dictionary act on the word hit by the right mouse click.
fn spelling_items(mut menu: PopupMenu, view: &WeakEntity<EditorView>, cx: &App) -> PopupMenu {
    let Some(editor) = view.upgrade() else {
        return menu;
    };
    let Some(word) = crate::spell_check::ContextWord::at_click(editor.read(cx), cx) else {
        return menu;
    };
    let editable = editor.read(cx).is_editable(cx);
    if editable {
        for (index, suggestion) in word.suggestions(cx).into_iter().take(8).enumerate() {
            let (view, word, replacement) = (view.clone(), word.clone(), suggestion.clone());
            menu = menu.item(
                PopupMenuItem::element(move |_, _| {
                    div()
                        .debug_selector(move || format!("spell-context-suggestion-{index}"))
                        .child(suggestion.clone())
                })
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |view, cx| word.replace(view, &replacement, cx));
                }),
            );
        }
    }
    let view = view.clone();
    menu.item(
        PopupMenuItem::element(|_, _| {
            div()
                .debug_selector(|| "spell-context-add-word".into())
                .child(crate::menus::command_title("spell.add-word"))
        })
        .on_click(move |_, window, cx| {
            if let Ok(Err(error)) = view.update(cx, |view, cx| word.add(view, cx)) {
                crate::workspace::report_error(&error, window, cx);
            }
        }),
    )
    .separator()
}
