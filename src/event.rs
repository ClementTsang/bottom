//! Some code around handling events.

use std::sync::mpsc::Sender;

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventState, KeyModifiers, MouseEvent, MouseEventKind,
};

use crate::{
    app::{App, layout_manager::WidgetDirection},
    collection::Data,
};

/// Events sent to the main thread.
#[derive(Debug)]
pub enum BottomEvent {
    Resize,
    KeyInput(KeyEvent),
    MouseInput(MouseEvent),
    PasteEvent(String),
    Update(Box<Data>),
    Clean,
    Terminate,
}

/// Events sent to the collection thread.
#[derive(Debug)]
pub enum CollectionThreadEvent {
    Reset,
}

/// Handle a [`MouseEvent`].
pub fn handle_mouse_event(event: MouseEvent, app: &mut App) {
    match event.kind {
        MouseEventKind::ScrollUp => app.handle_scroll_up(),
        MouseEventKind::ScrollDown => app.handle_scroll_down(),
        MouseEventKind::Down(button) => {
            let (x, y) = (event.column, event.row);
            if !app.app_config_fields.disable_click {
                match button {
                    crossterm::event::MouseButton::Left => {
                        // Trigger left click widget activity
                        app.on_left_mouse_up(x, y);
                    }
                    crossterm::event::MouseButton::Right => {}
                    _ => {}
                }
            }
        }
        _ => {}
    };
}

/// Try and convert a character to uppercase if it cleanly
/// converts to just one uppercase character.
///
/// Note we do this instead of `to_ascii_uppercase` as this
/// is effectively used to "fix" text input if there's a race
/// condition with converting to Kitty's all-keys mode. To be
/// more specific:
///
/// - You switch into a text box
/// - You somehow also press another key at the same time right
///   before our text box check fires to add flags.
/// - That key is now potentially not treated as uppercase.
///
/// It's a very silly thing but eh might as well catch it.
fn to_single_uppercase(c: char) -> char {
    single_char_or(c.to_uppercase(), c)
}

/// Flip the case of a character if it cleanly converts to just one character.
fn flip_single_case(c: char) -> char {
    if c.is_uppercase() {
        single_char_or(c.to_lowercase(), c)
    } else {
        to_single_uppercase(c)
    }
}

/// Return the only character in `chars`, or `fallback` if there is not exactly one.
fn single_char_or(mut chars: impl Iterator<Item = char>, fallback: char) -> char {
    match (chars.next(), chars.next()) {
        (Some(c), None) => c,
        _ => fallback,
    }
}

/// Apply Caps Lock to a character typed into a text field.
///
/// In Kitty's all-keys mode, letters arrive with the Caps Lock state, and
/// either unshifted or as the shifted letter (with Shift removed). This handles
/// keys sent in that mode right before the terminal processes the switch back
/// to sending text.
fn apply_caps_lock_in_text_field(mut event: KeyEvent, is_in_text_field: bool) -> KeyEvent {
    if is_in_text_field
        && event.state.contains(KeyEventState::CAPS_LOCK)
        && event.modifiers.is_empty()
        && let KeyCode::Char(c) = event.code
    {
        event.code = KeyCode::Char(flip_single_case(c));
    }

    event
}

/// Handle a [`KeyEvent`].
pub fn handle_key_event_or_break(
    event: KeyEvent, app: &mut App, reset_sender: &Sender<CollectionThreadEvent>,
) -> bool {
    // c_debug!("KeyEvent: {event:?}");

    let event = apply_caps_lock_in_text_field(event, app.is_in_text_field());

    if event.modifiers.is_empty() {
        match event.code {
            KeyCode::Char('q') | KeyCode::Char('Q') if !app.is_in_text_field() => return true,
            KeyCode::End => app.skip_to_last(),
            KeyCode::Home => app.skip_to_first(),
            KeyCode::Up => app.on_up_key(),
            KeyCode::Down => app.on_down_key(),
            KeyCode::Left => app.on_left_key(),
            KeyCode::Right => app.on_right_key(),
            KeyCode::Char(' ') if !app.is_in_search_widget() => app.on_space_key(),
            KeyCode::Char(caught_char) => app.on_char_key(caught_char),
            KeyCode::Esc => app.on_esc(),
            KeyCode::Enter => app.on_enter(),
            KeyCode::Tab => app.on_tab(),
            KeyCode::Backspace => app.on_backspace(),
            KeyCode::Delete => app.on_delete(),
            KeyCode::F(1) => app.toggle_ignore_case(),
            KeyCode::F(2) => app.toggle_search_whole_word(),
            KeyCode::F(3) => app.toggle_search_regex(),
            KeyCode::F(5) => app.toggle_tree_mode(),
            KeyCode::F(6) => app.toggle_sort_menu(),
            KeyCode::F(9) => app.kill_current_process(),
            KeyCode::PageDown => app.on_page_down(),
            KeyCode::PageUp => app.on_page_up(),
            _ => {}
        }
    } else {
        // Otherwise, track the modifier as well...
        if let KeyModifiers::ALT = event.modifiers {
            match event.code {
                KeyCode::Char('c') | KeyCode::Char('C') => app.toggle_ignore_case(),
                KeyCode::Char('w') | KeyCode::Char('W') => app.toggle_search_whole_word(),
                KeyCode::Char('r') | KeyCode::Char('R') => app.toggle_search_regex(),
                KeyCode::Char('h') => app.on_left_key(),
                KeyCode::Char('l') => app.on_right_key(),
                _ => {}
            }
        } else if let KeyModifiers::CONTROL = event.modifiers {
            if event.code == KeyCode::Char('c') {
                return true;
            }

            match event.code {
                KeyCode::Char('f') => app.on_slash(),
                KeyCode::Left => app.move_widget_selection(&WidgetDirection::Left),
                KeyCode::Right => app.move_widget_selection(&WidgetDirection::Right),
                KeyCode::Up => app.move_widget_selection(&WidgetDirection::Up),
                KeyCode::Down => app.move_widget_selection(&WidgetDirection::Down),
                KeyCode::Char('r') if reset_sender.send(CollectionThreadEvent::Reset).is_ok() => {
                    app.reset();
                }
                KeyCode::Char('a') => app.skip_cursor_beginning(),
                KeyCode::Char('e') => app.skip_cursor_end(),
                KeyCode::Char('u') if app.is_in_text_field() => app.clear_search(),
                KeyCode::Char('w') => app.clear_previous_word(),
                KeyCode::Char('h') => app.on_backspace(),
                KeyCode::Char('d') => app.scroll_half_page_down(),
                KeyCode::Char('u') => app.scroll_half_page_up(),
                // KeyCode::Char('j') => {}, // Move down
                // KeyCode::Char('k') => {}, // Move up
                // KeyCode::Char('h') => {}, // Move right
                // KeyCode::Char('l') => {}, // Move left
                // Can't do now, CTRL+BACKSPACE doesn't work and graphemes
                // are hard to iter while truncating last (eloquently).
                // KeyCode::Backspace => app.skip_word_backspace(),
                _ => {}
            }
        } else if let KeyModifiers::SHIFT = event.modifiers {
            match event.code {
                KeyCode::Left => app.move_widget_selection(&WidgetDirection::Left),
                KeyCode::Right => app.move_widget_selection(&WidgetDirection::Right),
                KeyCode::Up => app.move_widget_selection(&WidgetDirection::Up),
                KeyCode::Down => app.move_widget_selection(&WidgetDirection::Down),
                KeyCode::Char('q' | 'Q') if !app.is_in_text_field() => return true,
                KeyCode::Char(caught_char) => app.on_char_key(to_single_uppercase(caught_char)),
                _ => {}
            }
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char, modifiers: KeyModifiers, state: KeyEventState) -> KeyEvent {
        KeyEvent::new_with_kind_and_state(
            KeyCode::Char(c),
            modifiers,
            crossterm::event::KeyEventKind::Press,
            state,
        )
    }

    #[test]
    fn caps_lock_applies_in_text_field() {
        let event = key('a', KeyModifiers::NONE, KeyEventState::CAPS_LOCK);
        assert_eq!(
            apply_caps_lock_in_text_field(event, true).code,
            KeyCode::Char('A')
        );
    }

    #[test]
    fn shift_and_caps_lock_flips_to_lowercase_in_text_field() {
        // Shift + Caps Lock + a in all-keys mode arrives as the shifted letter, without Shift.
        let event = key('A', KeyModifiers::NONE, KeyEventState::CAPS_LOCK);
        assert_eq!(
            apply_caps_lock_in_text_field(event, true).code,
            KeyCode::Char('a')
        );
    }

    #[test]
    fn caps_lock_is_ignored_outside_text_field() {
        let event = key('a', KeyModifiers::NONE, KeyEventState::CAPS_LOCK);
        assert_eq!(apply_caps_lock_in_text_field(event, false), event);
    }

    #[test]
    fn unchanged_without_caps_lock_or_with_modifiers() {
        let event = key('a', KeyModifiers::NONE, KeyEventState::NONE);
        assert_eq!(apply_caps_lock_in_text_field(event, true), event);

        let event = key('A', KeyModifiers::SHIFT, KeyEventState::CAPS_LOCK);
        assert_eq!(apply_caps_lock_in_text_field(event, true), event);

        for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
            let event = key('u', modifiers, KeyEventState::CAPS_LOCK);
            assert_eq!(apply_caps_lock_in_text_field(event, true), event);
        }
    }

    #[test]
    fn non_single_uppercase_chars_are_unchanged() {
        for c in ['1', '/', 'ß'] {
            let event = key(c, KeyModifiers::NONE, KeyEventState::CAPS_LOCK);
            assert_eq!(apply_caps_lock_in_text_field(event, true), event);
        }

        let event = key('ж', KeyModifiers::NONE, KeyEventState::CAPS_LOCK);
        assert_eq!(
            apply_caps_lock_in_text_field(event, true).code,
            KeyCode::Char('Ж')
        );
    }
}
