use super::*;

fn press(key: &str, code: Code) -> Press {
    Press {
        key: key.parse().unwrap(),
        code,
        modifiers: Modifiers::empty(),
        repeat: false,
        typing: false,
    }
}

#[test]
fn a_text_field_keeps_its_keys_but_for_the_palette() {
    let typed = |key, code, modifiers| Press {
        modifiers,
        typing: true,
        ..press(key, code)
    };
    let none = Modifiers::empty();
    assert_eq!(
        command(&typed("s", Code::KeyS, none), Place::List, false),
        None
    );
    assert_eq!(
        command(&typed("/", Code::Slash, none), Place::List, false),
        None
    );
    let palette = typed("k", Code::KeyK, Modifiers::CONTROL);
    assert_eq!(
        command(&palette, Place::List, false),
        Some(Command::Palette)
    );
}

#[test]
fn a_letter_works_on_any_layout_and_with_caps_lock() {
    for key in ["s", "S", "ы"] {
        assert_eq!(
            command(&press(key, Code::KeyS), Place::List, false),
            Some(Command::SetStatus)
        );
    }
    // Dvorak: the letter counts, not the place.
    assert_eq!(command(&press("x", Code::KeyB), Place::Issue, false), None);
}

#[test]
fn a_held_key_moves_the_cursor_and_repeats_nothing_else() {
    let held = |key, code| Press {
        repeat: true,
        ..press(key, code)
    };
    assert_eq!(
        command(&held("j", Code::KeyJ), Place::List, false),
        Some(Command::Down)
    );
    assert_eq!(command(&held("i", Code::KeyI), Place::List, false), None);
}

#[test]
fn the_browsers_own_shortcuts_stay_its_own() {
    for modifiers in [Modifiers::CONTROL, Modifiers::META, Modifiers::ALT] {
        let press = Press {
            modifiers,
            ..press("s", Code::KeyS)
        };
        assert_eq!(command(&press, Place::List, false), None);
    }
}

#[test]
fn a_sign_counts_and_not_how_it_is_typed() {
    // On a German keyboard Shift and 7 make a slash.
    let slash = Press {
        modifiers: Modifiers::SHIFT,
        ..press("/", Code::Digit7)
    };
    assert_eq!(command(&slash, Place::Other, false), Some(Command::Palette));
    let palette = Press {
        modifiers: Modifiers::META,
        ..press("k", Code::KeyK)
    };
    assert_eq!(
        command(&palette, Place::Issue, false),
        Some(Command::Palette)
    );
    let alone = command(&press("k", Code::KeyK), Place::Other, false);
    assert_eq!(alone, Some(Command::Up));
}

#[test]
fn two_keys_lead_to_a_place_and_the_second_alone_does_not() {
    let (g, i) = (press("g", Code::KeyG), press("i", Code::KeyI));
    assert!(is_first(&g) && !is_first(&i));
    assert!(!is_first(&Press { typing: true, ..g }));
    for place in EVERYWHERE {
        assert_eq!(command(&i, *place, true), Some(Command::Inbox));
    }
    assert_eq!(command(&i, Place::List, false), Some(Command::AssignToMe));
    assert_eq!(command(&press("k", Code::KeyK), Place::List, true), None);
}

#[test]
fn a_key_has_the_name_that_is_on_the_keyboard() {
    for (key, apple, other) in [
        ("g i", "G then I", "G then I"),
        ("Mod+k", "⌘K", "Ctrl K"),
        ("Mod+Shift+o", "⌘⇧O", "Ctrl Shift O"),
        ("Mod+Backspace", "⌘⌫", "Ctrl Backspace"),
        ("Alt+Enter", "⌥↵", "Alt Enter"),
        ("Shift+ArrowUp", "⇧Up", "Shift Up"),
    ] {
        assert_eq!(shown_on(true, key), apple);
        assert_eq!(shown_on(false, key), other);
    }
}

#[test]
fn a_comma_and_a_period_count_by_their_place_with_shift() {
    let pressed = |key, code, modifiers| {
        let press = Press {
            modifiers,
            ..press(key, code)
        };
        command(&press, Place::Issue, false)
    };
    let both = Modifiers::CONTROL | Modifiers::SHIFT;
    for (key, code, expected) in [
        ("<", Code::Comma, Command::CopyLink),
        (";", Code::Comma, Command::CopyLink),
        (">", Code::Period, Command::CopyBranch),
        (":", Code::Period, Command::CopyBranch),
    ] {
        assert_eq!(pressed(key, code, both), Some(expected), "{key}");
    }
    let copy = pressed(".", Code::Period, Modifiers::META);
    assert_eq!(copy, Some(Command::CopyKey));
}

#[test]
fn no_two_commands_share_a_key_in_one_place() {
    for place in EVERYWHERE {
        let here = BINDINGS.iter().filter(|b| b.places.contains(place));
        let mut keys: Vec<_> = here.flat_map(|b| b.keys).collect();
        let all = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), all, "{place:?}");
    }
}
