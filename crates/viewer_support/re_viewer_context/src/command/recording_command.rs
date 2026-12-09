use egui::os::OperatingSystem;
use egui::{Id, Key, KeyboardShortcut, Modifiers};
use re_log_types::StoreId;
use re_ui::{ContextExt as _, UiExt as _};
use smallvec::{SmallVec, smallvec};

use super::CommandEnvironment;

/// Interface for sending [`RecordingCommand`] messages.
pub trait RecordingCommandSender {
    fn send_recording_command(&self, command: RecordingCommand);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SetPlaybackSpeed(pub egui::emath::OrderedFloat<f32>);

impl Default for SetPlaybackSpeed {
    fn default() -> Self {
        Self(egui::emath::OrderedFloat(1.0))
    }
}

/// A command that acts on a specific recording.
///
/// Unlike [`re_ui::UICommand`], these carry the [`StoreId`] of the recording they act on,
/// so they can be used both from the command palette (acting on the active recording)
/// and from menus and buttons (acting on a specific recording).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RecordingCommand {
    /// The recording this command acts on.
    pub recording_id: StoreId,

    /// What to do with the recording.
    pub kind: RecordingCommandKind,
}

/// What a [`RecordingCommand`] does to its recording.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, strum_macros::EnumIter, strum_macros::IntoStaticStr,
)]
#[strum(serialize_all = "snake_case")]
pub enum RecordingCommandKind {
    /// Save the recording, or all selected recordings.
    Save,

    /// Save the current time selection of the recording.
    SaveTimeSelection,

    /// Save the active blueprint of the recording.
    SaveBlueprint,

    /// Close the recording.
    Close,

    /// Undo the latest blueprint edit.
    UndoBlueprintEdit,

    /// Redo the latest undone blueprint edit.
    RedoBlueprintEdit,

    /// Add a view or container to the viewport.
    OpenAddViewOrContainerDialog,

    /// Reset the active blueprint to the default one.
    ResetBlueprintToDefault,

    /// Reset the active blueprint to a heuristic one.
    ResetBlueprintToHeuristic,

    /// Discard all changes to the active blueprint.
    ResetBlueprint,

    ToggleTimePanel,

    #[cfg(debug_assertions)]
    ToggleBlueprintInspectionPanel,

    // Playback:
    TogglePlayPause,
    SeekToPreviousEvent,
    SeekToNextEvent,
    SeekBackwardShort,
    SeekForwardShort,
    SeekBackwardLong,
    SeekForwardLong,
    SeekToStart,
    SeekToEndAndFollow,
    PlaybackSpeed(SetPlaybackSpeed),

    // Dev-tools:
    #[cfg(not(target_arch = "wasm32"))]
    PrintChunkStore,

    #[cfg(not(target_arch = "wasm32"))]
    PrintBlueprintStore,

    #[cfg(not(target_arch = "wasm32"))]
    PrintPrimaryCache,
}

impl RecordingCommand {
    /// All commands that act on the given recording.
    pub fn all_for_recording(recording_id: &StoreId) -> impl Iterator<Item = Self> {
        use strum::IntoEnumIterator as _;
        let recording_id = recording_id.clone();
        RecordingCommandKind::iter().map(move |kind| Self {
            recording_id: recording_id.clone(),
            kind,
        })
    }

    /// Show this command as a menu-button.
    ///
    /// If clicked, enqueue the command.
    pub fn menu_button_ui(
        self,
        ui: &mut egui::Ui,
        command_sender: &impl RecordingCommandSender,
    ) -> egui::Response {
        let Self { recording_id, kind } = self;
        kind.menu_button_ui(ui, Some(&recording_id), command_sender)
    }

    /// Show this command as `button`.
    ///
    /// The button is disabled if there is a `disabled_reason`, which is then its hover text.
    /// If clicked, enqueue the command.
    pub fn button_ui(
        self,
        ui: &mut egui::Ui,
        button: impl egui::Widget,
        disabled_reason: Option<&str>,
        command_sender: &impl RecordingCommandSender,
    ) -> egui::Response {
        let mut response = ui
            .add_enabled(disabled_reason.is_none(), button)
            .on_hover_text(self.kind.tooltip());
        if let Some(disabled_reason) = disabled_reason {
            response = response.on_disabled_hover_text(disabled_reason);
        }

        if response.clicked() {
            command_sender.send_recording_command(self);
        }

        response
    }

    /// Show this command as a small icon button, see [`Self::button_ui`].
    ///
    /// The command needs an icon, see [`RecordingCommandKind::icon`].
    pub fn icon_button_ui(
        self,
        ui: &mut egui::Ui,
        disabled_reason: Option<&str>,
        command_sender: &impl RecordingCommandSender,
    ) -> Option<egui::Response> {
        let Some(icon) = self.kind.icon() else {
            re_log::debug_panic!("{:?} has no icon to show as a button", self.kind);
            return None;
        };

        let button = ui.small_icon_button_widget(icon, self.kind.text());
        Some(self.button_ui(ui, button, disabled_reason, command_sender))
    }
}

impl RecordingCommandKind {
    /// Is this a "timeline" command, i.e. playback bound to a space/arrow key
    /// (or the playback-speed chord)?
    ///
    /// These keys must be consumed early (in `on_begin_pass`) so egui doesn't first use
    /// them to move keyboard focus or scroll — see [`super::consume_timeline_shortcut`].
    pub fn is_timeline(self) -> bool {
        matches!(
            self,
            Self::TogglePlayPause
                | Self::SeekToPreviousEvent
                | Self::SeekToNextEvent
                | Self::SeekBackwardShort
                | Self::SeekForwardShort
                | Self::SeekBackwardLong
                | Self::SeekForwardLong
                | Self::SeekToStart
                | Self::SeekToEndAndFollow
                | Self::PlaybackSpeed(_)
        )
    }

    /// Does this command only exist in debug builds?
    ///
    /// Such commands are marked with an orange "debug only" badge in the UI.
    #[cfg(debug_assertions)]
    pub fn is_debug_only(self) -> bool {
        matches!(self, Self::ToggleBlueprintInspectionPanel)
    }

    /// Pair this command with the active recording (from `env`) to make it dispatchable.
    ///
    /// Returns `None` when there is no active recording.
    pub fn for_environment(self, env: &CommandEnvironment) -> Option<RecordingCommand> {
        env.recording.clone().map(|recording_id| RecordingCommand {
            recording_id,
            kind: self,
        })
    }

    pub fn text(self) -> &'static str {
        self.text_and_tooltip().0
    }

    pub fn tooltip(self) -> &'static str {
        self.text_and_tooltip().1
    }

    pub fn text_and_tooltip(self) -> (&'static str, &'static str) {
        match self {
            Self::Save => (
                "Save recording…",
                "Save all data to a Rerun data file (.rrd)",
            ),

            Self::SaveTimeSelection => (
                "Save current time selection…",
                "Save data for the current loop selection to a Rerun data file (.rrd)",
            ),

            Self::SaveBlueprint => (
                "Save blueprint…",
                "Save the current viewer setup as a Rerun blueprint file (.rbl)",
            ),

            Self::Close => (
                "Close current recording",
                "Close the current recording (unsaved data will be lost)",
            ),

            Self::UndoBlueprintEdit => (
                "Undo",
                "Undo the last blueprint edit for the open recording",
            ),
            Self::RedoBlueprintEdit => ("Redo", "Redo the last undone thing"),

            Self::OpenAddViewOrContainerDialog => (
                "Add view or container…",
                "Add a new view or container to the viewport",
            ),

            Self::ResetBlueprintToDefault => (
                "Reset to default blueprint",
                "Clear active blueprint and use the default blueprint instead. If no default blueprint is set, this will use a heuristic blueprint.",
            ),

            Self::ResetBlueprintToHeuristic => (
                "Reset to heuristic blueprint",
                "Re-populate viewport with automatically chosen views using default visualizers",
            ),

            Self::ResetBlueprint => (
                "Reset current blueprint",
                "Discard all changes made to the current blueprint",
            ),

            Self::ToggleTimePanel => ("Toggle time panel", "Toggle the bottom panel"),

            #[cfg(debug_assertions)]
            Self::ToggleBlueprintInspectionPanel => (
                "Toggle blueprint inspection panel",
                "Inspect the timeline of the internal blueprint data.",
            ),

            Self::TogglePlayPause => ("Toggle play/pause", "Either play or pause the time"),
            Self::SeekToPreviousEvent => (
                "Previous event",
                "Move the time marker back to the previous point in time that has any logged data",
            ),
            Self::SeekToNextEvent => (
                "Next event",
                "Move the time marker forward to the next point in time that has any logged data",
            ),
            Self::SeekBackwardShort => (
                "Backward 0.1s",
                "Move the time marker backward by 0.1 seconds, or by 1 tick on a sequence timeline",
            ),
            Self::SeekForwardShort => (
                "Forward 0.1s",
                "Move the time marker forward by 0.1 seconds, or by 1 tick on a sequence timeline",
            ),
            Self::SeekBackwardLong => (
                "Backward 1s",
                "Move the time marker backward by 1 second, or by 10 ticks on a sequence timeline",
            ),
            Self::SeekForwardLong => (
                "Forward 1s",
                "Move the time marker forward by 1 second, or by 10 ticks on a sequence timeline",
            ),
            Self::SeekToStart => ("Start of timeline", "Go to the beginning of the timeline"),
            Self::SeekToEndAndFollow => (
                "End of timeline",
                "Go to end of timeline and follow the latest data as it streams in",
            ),

            Self::PlaybackSpeed(_) => (
                "Set playback speed",
                "This is a chord, so you can press 5+0 to set the speed to 50x",
            ),

            #[cfg(not(target_arch = "wasm32"))]
            Self::PrintChunkStore => (
                "Print datastore",
                "Prints the entire chunk store to the console and clipboard. WARNING: this may be A LOT of text.",
            ),
            #[cfg(not(target_arch = "wasm32"))]
            Self::PrintBlueprintStore => (
                "Print blueprint store",
                "Prints the entire blueprint store to the console and clipboard. WARNING: this may be A LOT of text.",
            ),
            #[cfg(not(target_arch = "wasm32"))]
            Self::PrintPrimaryCache => (
                "Print primary cache",
                "Prints the state of the entire primary cache to the console and clipboard. WARNING: this may be A LOT of text.",
            ),
        }
    }

    pub fn icon(self) -> Option<&'static re_ui::Icon> {
        match self {
            Self::OpenAddViewOrContainerDialog => Some(&re_ui::icons::ADD),
            Self::ResetBlueprintToDefault
            | Self::ResetBlueprintToHeuristic
            | Self::ResetBlueprint => Some(&re_ui::icons::RESET),
            _ => None,
        }
    }

    /// All keyboard shortcuts, with the primary first.
    pub fn kb_shortcuts(self, os: OperatingSystem) -> SmallVec<[KeyboardShortcut; 2]> {
        fn key(key: Key) -> KeyboardShortcut {
            KeyboardShortcut::new(Modifiers::NONE, key)
        }

        fn cmd(key: Key) -> KeyboardShortcut {
            KeyboardShortcut::new(Modifiers::COMMAND, key)
        }

        fn shift(key: Key) -> KeyboardShortcut {
            KeyboardShortcut::new(Modifiers::SHIFT, key)
        }

        fn cmd_shift(key: Key) -> KeyboardShortcut {
            KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, key)
        }

        fn cmd_alt(key: Key) -> KeyboardShortcut {
            KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::ALT, key)
        }

        fn ctrl_shift(key: Key) -> KeyboardShortcut {
            KeyboardShortcut::new(Modifiers::CTRL | Modifiers::SHIFT, key)
        }

        match self {
            Self::Save => smallvec![cmd(Key::S)],
            Self::SaveTimeSelection => smallvec![cmd_alt(Key::S)],
            Self::SaveBlueprint => smallvec![],
            Self::Close => smallvec![],

            Self::UndoBlueprintEdit => super::undo_shortcuts(),
            Self::RedoBlueprintEdit => super::redo_shortcuts(os),

            Self::OpenAddViewOrContainerDialog => smallvec![],
            Self::ResetBlueprintToDefault => smallvec![],
            Self::ResetBlueprintToHeuristic => smallvec![],
            Self::ResetBlueprint => smallvec![],

            Self::ToggleTimePanel => smallvec![ctrl_shift(Key::T)],

            #[cfg(debug_assertions)]
            Self::ToggleBlueprintInspectionPanel => smallvec![ctrl_shift(Key::I)],

            Self::TogglePlayPause => smallvec![key(Key::Space)],
            Self::SeekToPreviousEvent => smallvec![cmd(Key::ArrowLeft)],
            Self::SeekToNextEvent => smallvec![cmd(Key::ArrowRight)],
            Self::SeekBackwardShort => smallvec![key(Key::ArrowLeft)],
            Self::SeekForwardShort => smallvec![key(Key::ArrowRight)],
            Self::SeekBackwardLong => smallvec![shift(Key::ArrowLeft)],
            Self::SeekForwardLong => smallvec![shift(Key::ArrowRight)],
            Self::SeekToStart => smallvec![cmd_shift(Key::ArrowLeft)],
            Self::SeekToEndAndFollow => smallvec![cmd_shift(Key::ArrowRight)],

            Self::PlaybackSpeed(_) => {
                // This is a chord, so no single shortcut.
                smallvec![]
            }

            #[cfg(not(target_arch = "wasm32"))]
            Self::PrintChunkStore | Self::PrintBlueprintStore | Self::PrintPrimaryCache => {
                smallvec![]
            }
        }
    }

    /// Primary keyboard shortcut
    pub fn primary_kb_shortcut(self, os: OperatingSystem) -> Option<KeyboardShortcut> {
        self.kb_shortcuts(os).first().copied()
    }

    /// Return the keyboard shortcut for this command, nicely formatted
    pub fn formatted_kb_shortcut(self, egui_ctx: &egui::Context) -> Option<String> {
        if matches!(self, Self::PlaybackSpeed(_)) {
            return Some("01-99".to_owned());
        }
        // Note: we only show the primary shortcut to the user.
        // The fallbacks are there for people who have muscle memory for the other shortcuts.
        let os = egui_ctx.os();
        self.primary_kb_shortcut(os)
            .map(|shortcut| re_ui::ShortcutText::keyboard_shortcut(os, shortcut))
    }

    /// Show this command as a menu-button.
    ///
    /// Disabled if `recording_id` is `None`;
    /// otherwise, if clicked, enqueue the command for that recording.
    pub fn menu_button_ui(
        self,
        ui: &mut egui::Ui,
        recording_id: Option<&StoreId>,
        command_sender: &impl RecordingCommandSender,
    ) -> egui::Response {
        let button = self.menu_button(ui.ctx());
        let response = ui
            .add_enabled(recording_id.is_some(), button)
            .on_hover_text(self.tooltip());

        if response.clicked()
            && let Some(recording_id) = recording_id
        {
            command_sender.send_recording_command(RecordingCommand {
                recording_id: recording_id.clone(),
                kind: self,
            });
            ui.close();
        }

        response
    }

    pub fn menu_button(self, egui_ctx: &egui::Context) -> egui::Button<'static> {
        let tokens = egui_ctx.tokens();

        let mut button = if let Some(icon) = self.icon() {
            egui::Button::image_and_text(
                icon.as_image()
                    .tint(tokens.label_button_icon_color)
                    .fit_to_exact_size(tokens.small_icon_size),
                self.text(),
            )
        } else {
            cfg_select! {
                debug_assertions => {
                    if self.is_debug_only() {
                        egui::Button::new((
                            self.text(),
                            re_ui::debug_only::debug_only_rich_text(&egui_ctx.global_style()),
                        ))
                    } else {
                        egui::Button::new(self.text())
                    }
                }
                _ => egui::Button::new(self.text()),
            }
        };

        if let Some(shortcut_text) = self.formatted_kb_shortcut(egui_ctx) {
            button = button.shortcut_text(shortcut_text);
        }

        button
    }

    /// Show what the command does and how to activate it
    pub fn tooltip_ui(self, ui: &mut egui::Ui) {
        let os = ui.os();

        ui.set_max_width(220.0);
        ui.label(self.tooltip());

        if let Some(shortcut) = self.primary_kb_shortcut(os) {
            re_ui::Help::new_without_title()
                .control("", re_ui::ShortcutText::keyboard_shortcut(os, shortcut))
                .ui(ui);
        }
    }

    /// A chord for setting the playback speed: type e.g. `5` then `0` for 50x speed.
    pub(super) fn handle_playback_chord(ctx: &egui::Context) -> Option<Self> {
        const CHORD_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);
        const NUMBER_KEYS: [Key; 10] = [
            Key::Num0,
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];

        fn key_to_digit(key: Key) -> Option<char> {
            let i = NUMBER_KEYS.iter().position(|&k| k == key)?;
            char::from_digit(i as u32, 10)
        }

        #[derive(Default, Clone)]
        struct PlaybackChordState {
            last_key_time: Option<web_time::Instant>,
            accumulated: String,
        }

        if ctx.text_edit_focused() {
            return None;
        }

        let mut chord_state = ctx.data_mut(|data| {
            data.get_temp_mut_or_default::<PlaybackChordState>(Id::NULL)
                .clone()
        });

        let now = web_time::Instant::now();

        let pressed_number = ctx.input(|i| {
            let mut pressed_number = NUMBER_KEYS.iter().find(|&&k| i.key_pressed(k)).copied();
            let has_other = i.keys_down.iter().any(|k| !NUMBER_KEYS.contains(k));

            if has_other || i.modifiers.any() {
                chord_state = PlaybackChordState::default();
                pressed_number = None;
            }

            pressed_number
        });

        // Check if timeout expired - clear old state
        if let Some(last_time) = chord_state.last_key_time
            && now.duration_since(last_time) >= CHORD_TIMEOUT
        {
            chord_state = PlaybackChordState::default();
        }

        let mut command = None;

        // Handle number key press
        if let Some(key) = pressed_number {
            if let Some(digit) = key_to_digit(key) {
                // Cap the length so key-repeat (e.g. holding `0`) can't grow this
                // unboundedly and overflow the `10.pow(leading_zeros)` below.
                if chord_state.accumulated.len() < 8 {
                    chord_state.accumulated.push(digit);
                }
            }

            chord_state.last_key_time = Some(now);

            // Leading zeros should divide the speed by 10 for each zero.
            // So e.g. 05 = 0.5x speed, 005 = 0.05x speed, etc.
            let leading_zeros = chord_state
                .accumulated
                .chars()
                .take_while(|&c| c == '0')
                .count();

            let factor = 10usize.pow(leading_zeros as u32);

            if let Ok(speed) = chord_state.accumulated.parse::<f32>()
                && speed > 0.0
            {
                command = Some(Self::PlaybackSpeed(SetPlaybackSpeed(
                    egui::emath::OrderedFloat(speed / factor as f32),
                )));
            }
        }

        ctx.data_mut(|data| data.insert_temp(Id::NULL, chord_state.clone()));

        command
    }
}
