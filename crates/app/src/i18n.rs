//! The language of the interface (ADR 0033): `birchpad-i18n`, which every crate translates its
//! texts with, and the setting that chooses it, `appearance.language` (`auto` follows the
//! system); `appearance.native-lang` puts the menu names and command titles of the user's own
//! Notepad++ translation before it.

use std::sync::Once;

use gpui_kit::component as gpui_component;

pub use birchpad_i18n::{count, get_or, slug, system_language};

/// Keeps both Birchpad and the toolkit's own text-field menus and dialogs in the
/// selected interface language.
pub fn set_language(code: &str) {
    install_toolkit_translations();
    birchpad_i18n::set_language(code);
    gpui_component::set_locale(code);
}

fn install_toolkit_translations() {
    static EXTEND: Once = Once::new();
    EXTEND.call_once(|| rust_i18n::extend!(gpui_component));
}

/// Takes `appearance.language` and `appearance.native-lang` from the settings.
pub fn apply(cx: &gpui_kit::App) {
    let appearance = &crate::app_state::AppState::global(cx).settings.appearance;
    set_language(birchpad_i18n::resolve(
        &appearance.language,
        system_language().as_deref(),
    ));
    let native = native_texts(&appearance.native_lang);
    birchpad_i18n::set_native_texts(native);
}

/// The interface language `-L<code>` asks for: one Birchpad has, by its language part (`ru-RU` is
/// `ru`; `auto` is the system's), or English, as Notepad++ falls back to for a translation it
/// does not have.
pub fn for_this_run(code: &str) -> &'static str {
    birchpad_i18n::resolve(code, system_language().as_deref())
}

/// The texts of the Notepad++ translation at `path`; none for an empty path, or a file that
/// does not read (said on the standard error).
pub fn native_texts(path: &str) -> Option<std::collections::HashMap<String, String>> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    let read = std::fs::read_to_string(path)
        .map_err(|error| error.to_string())
        .and_then(|xml| birchpad_config::parse_native_lang(&xml));
    match read {
        Ok(native) => Some(native.texts),
        Err(error) => {
            eprintln!("{path}: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_and_panel_labels_have_entries_in_every_locale() {
        use birchpad_i18n::{LOCALES, Value, parse_locale};

        let keys = birchpad_commands::COMMANDS
            .iter()
            .map(|command| crate::menus::command_key(command.id))
            .chain(
                crate::panels::PanelKind::ALL
                    .into_iter()
                    .map(|panel| format!("panel.{}", panel.id())),
            )
            .collect::<Vec<_>>();
        for (code, raw) in LOCALES {
            let locale = parse_locale(raw).unwrap();
            for key in &keys {
                assert!(
                    matches!(locale.values.get(key), Some(Value::Text(text)) if !text.trim().is_empty()),
                    "{code}: missing label {key}"
                );
            }
        }
    }

    #[test]
    fn toolkit_context_menu_actions_and_dialogs_use_the_selected_language() {
        install_toolkit_translations();
        for (locale, cut, copy, paste, all, cancel) in [
            ("en", "Cut", "Copy", "Paste", "Select All", "Cancel"),
            (
                "de",
                "Ausschneiden",
                "Kopieren",
                "Einfügen",
                "Alles auswählen",
                "Abbrechen",
            ),
            (
                "es",
                "Cortar",
                "Copiar",
                "Pegar",
                "Seleccionar todo",
                "Cancelar",
            ),
            (
                "fr",
                "Couper",
                "Copier",
                "Coller",
                "Tout sélectionner",
                "Annuler",
            ),
            (
                "ru",
                "Вырезать",
                "Скопировать",
                "Вставить",
                "Выбрать все",
                "Отмена",
            ),
        ] {
            for (key, expected) in [
                ("Input.Cut", cut),
                ("Input.Copy", copy),
                ("Input.Paste", paste),
                ("Input.Select All", all),
                ("Dialog.cancel", cancel),
            ] {
                assert_eq!(
                    gpui_component::_rust_i18n_translate(locale, key),
                    expected,
                    "{locale}: {key}"
                );
            }
        }
    }
}
