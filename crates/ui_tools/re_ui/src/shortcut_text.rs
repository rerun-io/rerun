use egui::os::OperatingSystem;
use egui::{ModifierNames, Modifiers};

/// Modifier names for hints outside of keyboard shortcuts, e.g. `Ctrl + Shift`.
const SPACED_NAMES: ModifierNames<'static> = ModifierNames {
    concat: " + ",
    ..ModifierNames::NAMES
};

/// Shortcuts and mouse gestures as plain text, spelled the same way everywhere in the viewer.
///
/// Keyboard shortcuts are spelled like in menus (`⌘S`, `Ctrl+S`).
/// A modifier combined with a mouse gesture is joined with ` + ` on every OS (`⌘ + scroll`, `Ctrl + scroll`).
/// Mouse gestures are lowercase, key names keep their capitalization.
pub struct ShortcutText;

impl ShortcutText {
    /// A keyboard shortcut, e.g. `⌘S` or `Ctrl+S`.
    pub fn keyboard_shortcut(os: OperatingSystem, shortcut: egui::KeyboardShortcut) -> String {
        let is_mac = os.is_mac();
        let names = if is_mac {
            ModifierNames::SYMBOLS
        } else {
            ModifierNames::NAMES
        };
        replace_arrow_symbols(&shortcut.format(&names, is_mac))
    }

    /// Modifiers held during a mouse gesture, e.g. `⌘ + scroll` or `Ctrl + scroll`.
    pub fn modifiers_and(os: OperatingSystem, modifiers: Modifiers, gesture: &str) -> String {
        if modifiers.is_none() {
            gesture.to_owned()
        } else {
            format!("{} + {gesture}", Self::modifiers(os, modifiers))
        }
    }

    /// Modifiers on their own: symbols on macOS (`⌥⇧`), names elsewhere (`Alt + Shift`).
    pub fn modifiers(os: OperatingSystem, modifiers: Modifiers) -> String {
        let is_mac = os.is_mac();
        let names = if is_mac {
            ModifierNames::SYMBOLS
        } else {
            SPACED_NAMES
        };
        names.format(&modifiers, is_mac)
    }
}

/// Spell arrow keys with glyphs our bundled fonts have.
///
/// egui's macOS key symbols for the arrow keys (`⏴⏵⏶⏷`) are missing from our bundled fonts,
/// and egui panics on missing glyphs.
fn replace_arrow_symbols(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '⏷' => '↓',
            '⏴' => '←',
            '⏵' => '→',
            '⏶' => '↑',
            c => c,
        })
        .collect()
}

/// Mouse button gestures as text.
pub struct MouseButtonText;

impl MouseButtonText {
    /// Clicking with `button`, e.g. `click` or `right-click`.
    pub fn click(button: egui::PointerButton) -> &'static str {
        match button {
            egui::PointerButton::Primary => "click",
            egui::PointerButton::Secondary => "right-click",
            egui::PointerButton::Middle => "middle-click",
            egui::PointerButton::Extra1 => "extra 1 mouse button",
            egui::PointerButton::Extra2 => "extra 2 mouse button",
        }
    }

    /// Dragging with `button`.
    ///
    /// The primary button is implied (`drag`), other buttons are named (`right-click + drag`).
    pub fn drag(button: egui::PointerButton) -> String {
        if button == egui::PointerButton::Primary {
            "drag".to_owned()
        } else {
            format!("{} + drag", Self::click(button))
        }
    }
}
