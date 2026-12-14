use egui::KeyboardShortcut;
use egui::os::OperatingSystem;
use re_ui::UICommand;
use smallvec::SmallVec;

use super::{
    BoundCommand, CommandEnvironment, RecordingCommandKind, RedapServerCommandKind,
    TableCommandKind,
};

/// What a command acts on, which decides where its target comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandScope {
    /// Acts on the viewer as a whole. Needs no target.
    Global,

    /// Acts on a recording: the active one, unless the caller names another.
    Recording,

    /// Acts on a Redap server: the selected one, unless the caller names another.
    RedapServer,

    /// Acts on the table (or dataset) currently being viewed.
    Table,
}

impl CommandScope {
    /// The prefix of every command id in this scope, without the separating dot.
    pub fn id_prefix(self) -> &'static str {
        match self {
            Self::Global => "ui",
            Self::Recording => "recording",
            Self::RedapServer => "server",
            Self::Table => "table",
        }
    }
}

/// A command of any type, without the target it acts on.
///
/// This is what the command palette lists, and what a remote caller names by
/// [`Self::id`]: the target is filled in by [`Self::bind`] from the
/// [`CommandEnvironment`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandKind {
    Ui(UICommand),
    Recording(RecordingCommandKind),
    RedapServer(RedapServerCommandKind),
    Table(TableCommandKind),
}

impl CommandKind {
    /// Every command that can be listed and run by id, in command palette order.
    ///
    /// Leaves out [`RecordingCommandKind::PlaybackSpeed`]: it takes an argument (the speed),
    /// so on its own it could only ever reset the speed to 1x.
    pub fn all() -> impl Iterator<Item = Self> {
        use strum::IntoEnumIterator as _;

        itertools::chain!(
            UICommand::iter().map(Self::Ui),
            RecordingCommandKind::iter()
                .filter(|kind| !matches!(kind, RecordingCommandKind::PlaybackSpeed(_)))
                .map(Self::Recording),
            RedapServerCommandKind::iter().map(Self::RedapServer),
            TableCommandKind::iter().map(Self::Table),
        )
    }

    /// Look up a command by its [`Self::id`].
    pub fn from_id(id: &str) -> Option<Self> {
        Self::all().find(|kind| kind.id() == id)
    }

    /// Identifier, e.g. `recording.toggle_play_pause`: the scope prefix, then the variant name.
    ///
    /// This is what remote callers name the command by, and often all an agent reads about it
    /// before deciding to run it, so the variant name must say what the command does on its own.
    pub fn id(self) -> String {
        let name: &'static str = match self {
            Self::Ui(cmd) => cmd.into(),
            Self::Recording(kind) => kind.into(),
            Self::RedapServer(kind) => kind.into(),
            Self::Table(kind) => kind.into(),
        };
        format!("{}.{name}", self.scope().id_prefix())
    }

    /// What the command acts on.
    pub fn scope(self) -> CommandScope {
        match self {
            Self::Ui(_) => CommandScope::Global,
            Self::Recording(_) => CommandScope::Recording,
            Self::RedapServer(_) => CommandScope::RedapServer,
            Self::Table(_) => CommandScope::Table,
        }
    }

    /// The name shown in the command palette.
    pub fn text(self) -> &'static str {
        self.text_and_tooltip().0
    }

    /// One-line description of what the command does.
    pub fn tooltip(self) -> &'static str {
        self.text_and_tooltip().1
    }

    /// [`Self::text`] and [`Self::tooltip`] together.
    pub fn text_and_tooltip(self) -> (&'static str, &'static str) {
        match self {
            Self::Ui(cmd) => cmd.text_and_tooltip(),
            Self::Recording(kind) => kind.text_and_tooltip(),
            Self::RedapServer(kind) => kind.text_and_tooltip(),
            Self::Table(kind) => kind.text_and_tooltip(),
        }
    }

    /// All keyboard shortcuts, with the primary first.
    pub fn kb_shortcuts(self, os: OperatingSystem) -> SmallVec<[KeyboardShortcut; 2]> {
        match self {
            Self::Ui(cmd) => cmd.kb_shortcuts(os),
            Self::Recording(kind) => kind.kb_shortcuts(os),
            Self::RedapServer(kind) => kind.kb_shortcuts(os),
            Self::Table(kind) => kind.kb_shortcuts(os),
        }
    }

    /// The primary keyboard shortcut, formatted for the platform of `egui_ctx`.
    pub fn formatted_kb_shortcut(self, egui_ctx: &egui::Context) -> Option<String> {
        match self {
            Self::Ui(cmd) => cmd.formatted_kb_shortcut(egui_ctx),
            Self::Recording(kind) => kind.formatted_kb_shortcut(egui_ctx),
            Self::RedapServer(kind) => kind.formatted_kb_shortcut(egui_ctx),
            Self::Table(kind) => kind.formatted_kb_shortcut(egui_ctx),
        }
    }

    /// Does this command only exist in debug builds?
    ///
    /// Such commands are marked with an orange "debug only" badge in the UI.
    #[cfg(debug_assertions)]
    pub fn is_debug_only(self) -> bool {
        match self {
            Self::Ui(cmd) => cmd.is_debug_only(),
            Self::Recording(kind) => kind.is_debug_only(),
            Self::RedapServer(_) | Self::Table(_) => false,
        }
    }

    /// Does running this command open a blocking native modal, such as a file dialog?
    ///
    /// While it is open the viewer stops painting and answering until a person dismisses it,
    /// so a remote caller must not run these unattended.
    pub fn opens_blocking_native_modal(self) -> bool {
        match self {
            Self::Ui(cmd) => match cmd {
                UICommand::OpenFile | UICommand::ImportFileIntoCurrentRecording => true,

                #[cfg(not(target_arch = "wasm32"))]
                UICommand::CaptureProfileTrace => true,

                UICommand::About
                | UICommand::OpenUrlDialog
                | UICommand::CloseAllRecordings
                | UICommand::SwitchToNextRecording
                | UICommand::SwitchToPreviousRecording
                | UICommand::NavigateBackInHistory
                | UICommand::NavigateForwardInHistory
                | UICommand::OpenRerunWebsite
                | UICommand::OpenDocsWebsite
                | UICommand::OpenDiscordWebsite
                | UICommand::ResetViewer
                | UICommand::ForgetTrustedBlueprints
                | UICommand::TogglePanelStateOverrides
                | UICommand::ToggleDevPanel
                | UICommand::ToggleChunkStoreBrowser
                | UICommand::ToggleTopPanel
                | UICommand::ToggleBlueprintPanel
                | UICommand::ExpandBlueprintPanel
                | UICommand::ToggleSelectionPanel
                | UICommand::ExpandSelectionPanel
                | UICommand::ToggleAgentPanel
                | UICommand::OpenSettings
                | UICommand::ToggleFullscreen
                | UICommand::ToggleCommandPalette
                | UICommand::OpenShareDialog
                | UICommand::CopyDirectLinkToClipboard
                | UICommand::CopyTimeSelectionLinkToClipboard
                | UICommand::CopyEntityHierarchyToClipboard
                | UICommand::OpenAddServerDialog => false,

                #[cfg(not(target_arch = "wasm32"))]
                UICommand::Quit
                | UICommand::OpenProfiler
                | UICommand::ZoomInUi
                | UICommand::ZoomOutUi
                | UICommand::ResetUiZoom
                | UICommand::CopyScreenshotToClipboard => false,

                #[cfg(debug_assertions)]
                UICommand::ToggleEguiDebugPanel
                | UICommand::DebugTools
                | UICommand::ResetEguiMemory
                | UICommand::PlayTestSound => false,

                #[cfg(target_arch = "wasm32")]
                UICommand::RestartWithWebGl | UICommand::RestartWithWebGpu => false,
            },

            Self::Recording(kind) => match kind {
                RecordingCommandKind::Save
                | RecordingCommandKind::SaveTimeSelection
                | RecordingCommandKind::SaveBlueprint => true,

                RecordingCommandKind::Close
                | RecordingCommandKind::UndoBlueprintEdit
                | RecordingCommandKind::RedoBlueprintEdit
                | RecordingCommandKind::OpenAddViewOrContainerDialog
                | RecordingCommandKind::ResetBlueprintToDefault
                | RecordingCommandKind::ResetBlueprintToHeuristic
                | RecordingCommandKind::ResetBlueprint
                | RecordingCommandKind::ToggleTimePanel
                | RecordingCommandKind::TogglePlayPause
                | RecordingCommandKind::SeekToPreviousEvent
                | RecordingCommandKind::SeekToNextEvent
                | RecordingCommandKind::SeekBackwardShort
                | RecordingCommandKind::SeekForwardShort
                | RecordingCommandKind::SeekBackwardLong
                | RecordingCommandKind::SeekForwardLong
                | RecordingCommandKind::SeekToStart
                | RecordingCommandKind::SeekToEndAndFollow
                | RecordingCommandKind::PlaybackSpeed(_) => false,

                #[cfg(debug_assertions)]
                RecordingCommandKind::ToggleBlueprintInspectionPanel => false,

                #[cfg(not(target_arch = "wasm32"))]
                RecordingCommandKind::PrintChunkStore
                | RecordingCommandKind::PrintBlueprintStore
                | RecordingCommandKind::PrintPrimaryCache => false,
            },

            Self::RedapServer(kind) => match kind {
                RedapServerCommandKind::Refresh
                | RedapServerCommandKind::OpenEditDialog
                | RedapServerCommandKind::CopyUrlToClipboard
                | RedapServerCommandKind::Remove => false,
            },

            Self::Table(kind) => match kind {
                TableCommandKind::Refresh
                | TableCommandKind::ResetBlueprintToDefault
                | TableCommandKind::UndoBlueprintEdit
                | TableCommandKind::RedoBlueprintEdit => false,
            },
        }
    }

    /// Does running this command throw away state that cannot be brought back from within the
    /// viewer: open data, blueprint edits, a configured server, or the viewer itself?
    pub fn is_destructive(self) -> bool {
        match self {
            Self::Ui(cmd) => match cmd {
                UICommand::CloseAllRecordings | UICommand::ResetViewer => true,

                // The user can trust each blueprint again.
                UICommand::ForgetTrustedBlueprints => false,

                #[cfg(not(target_arch = "wasm32"))]
                UICommand::Quit => true,

                #[cfg(target_arch = "wasm32")]
                UICommand::RestartWithWebGl | UICommand::RestartWithWebGpu => true,

                UICommand::About
                | UICommand::OpenFile
                | UICommand::OpenUrlDialog
                | UICommand::ImportFileIntoCurrentRecording
                | UICommand::SwitchToNextRecording
                | UICommand::SwitchToPreviousRecording
                | UICommand::NavigateBackInHistory
                | UICommand::NavigateForwardInHistory
                | UICommand::OpenRerunWebsite
                | UICommand::OpenDocsWebsite
                | UICommand::OpenDiscordWebsite
                | UICommand::TogglePanelStateOverrides
                | UICommand::ToggleDevPanel
                | UICommand::ToggleChunkStoreBrowser
                | UICommand::ToggleTopPanel
                | UICommand::ToggleBlueprintPanel
                | UICommand::ExpandBlueprintPanel
                | UICommand::ToggleSelectionPanel
                | UICommand::ExpandSelectionPanel
                | UICommand::ToggleAgentPanel
                | UICommand::OpenSettings
                | UICommand::ToggleFullscreen
                | UICommand::ToggleCommandPalette
                | UICommand::OpenShareDialog
                | UICommand::CopyDirectLinkToClipboard
                | UICommand::CopyTimeSelectionLinkToClipboard
                | UICommand::CopyEntityHierarchyToClipboard
                | UICommand::OpenAddServerDialog => false,

                #[cfg(not(target_arch = "wasm32"))]
                UICommand::OpenProfiler
                | UICommand::CaptureProfileTrace
                | UICommand::ZoomInUi
                | UICommand::ZoomOutUi
                | UICommand::ResetUiZoom
                | UICommand::CopyScreenshotToClipboard => false,

                #[cfg(debug_assertions)]
                UICommand::ToggleEguiDebugPanel
                | UICommand::DebugTools
                | UICommand::ResetEguiMemory
                | UICommand::PlayTestSound => false,
            },

            Self::Recording(kind) => match kind {
                RecordingCommandKind::Close
                | RecordingCommandKind::ResetBlueprintToDefault
                | RecordingCommandKind::ResetBlueprintToHeuristic
                | RecordingCommandKind::ResetBlueprint => true,

                RecordingCommandKind::Save
                | RecordingCommandKind::SaveTimeSelection
                | RecordingCommandKind::SaveBlueprint
                | RecordingCommandKind::UndoBlueprintEdit
                | RecordingCommandKind::RedoBlueprintEdit
                | RecordingCommandKind::OpenAddViewOrContainerDialog
                | RecordingCommandKind::ToggleTimePanel
                | RecordingCommandKind::TogglePlayPause
                | RecordingCommandKind::SeekToPreviousEvent
                | RecordingCommandKind::SeekToNextEvent
                | RecordingCommandKind::SeekBackwardShort
                | RecordingCommandKind::SeekForwardShort
                | RecordingCommandKind::SeekBackwardLong
                | RecordingCommandKind::SeekForwardLong
                | RecordingCommandKind::SeekToStart
                | RecordingCommandKind::SeekToEndAndFollow
                | RecordingCommandKind::PlaybackSpeed(_) => false,

                #[cfg(debug_assertions)]
                RecordingCommandKind::ToggleBlueprintInspectionPanel => false,

                #[cfg(not(target_arch = "wasm32"))]
                RecordingCommandKind::PrintChunkStore
                | RecordingCommandKind::PrintBlueprintStore
                | RecordingCommandKind::PrintPrimaryCache => false,
            },

            Self::RedapServer(kind) => match kind {
                RedapServerCommandKind::Remove => true,
                RedapServerCommandKind::Refresh
                | RedapServerCommandKind::OpenEditDialog
                | RedapServerCommandKind::CopyUrlToClipboard => false,
            },

            Self::Table(kind) => match kind {
                TableCommandKind::ResetBlueprintToDefault => true,
                TableCommandKind::Refresh
                | TableCommandKind::UndoBlueprintEdit
                | TableCommandKind::RedoBlueprintEdit => false,
            },
        }
    }

    /// Can the user easily undo running this command?
    ///
    /// Not necessarily by cmd-Z style undo. Undoing by clicking somewhere is also fine.
    /// In other words: any non-destructive edit is considered easily undone.
    ///
    /// An agent may run such a command without asking first. Opening a dialog, a panel, or a
    /// website counts as undoable, since the user can close it again. Writing files, replacing
    /// the clipboard, and adding data to a recording do not.
    pub fn is_easily_undone(self) -> bool {
        match self {
            Self::Ui(cmd) => match cmd {
                UICommand::CloseAllRecordings
                | UICommand::ResetViewer
                | UICommand::ImportFileIntoCurrentRecording
                | UICommand::CopyDirectLinkToClipboard
                | UICommand::CopyTimeSelectionLinkToClipboard
                | UICommand::CopyEntityHierarchyToClipboard => false,

                // These can reopen a closed recording, or (on web) leave the viewer.
                UICommand::NavigateBackInHistory | UICommand::NavigateForwardInHistory => false,

                #[cfg(not(target_arch = "wasm32"))]
                UICommand::Quit
                | UICommand::CaptureProfileTrace
                | UICommand::CopyScreenshotToClipboard
                | UICommand::OpenProfiler => false,

                #[cfg(target_arch = "wasm32")]
                UICommand::RestartWithWebGl | UICommand::RestartWithWebGpu => false,

                UICommand::About
                | UICommand::OpenFile
                | UICommand::OpenUrlDialog
                | UICommand::SwitchToNextRecording
                | UICommand::SwitchToPreviousRecording
                | UICommand::OpenRerunWebsite
                | UICommand::OpenDocsWebsite
                | UICommand::OpenDiscordWebsite
                | UICommand::TogglePanelStateOverrides
                | UICommand::ToggleDevPanel
                | UICommand::ToggleChunkStoreBrowser
                | UICommand::ToggleTopPanel
                | UICommand::ToggleBlueprintPanel
                | UICommand::ExpandBlueprintPanel
                | UICommand::ToggleSelectionPanel
                | UICommand::ExpandSelectionPanel
                | UICommand::ToggleAgentPanel
                | UICommand::OpenSettings
                | UICommand::ToggleFullscreen
                | UICommand::ToggleCommandPalette
                | UICommand::OpenShareDialog
                | UICommand::OpenAddServerDialog => true,

                // Only takes away what web views may load.
                UICommand::ForgetTrustedBlueprints => true,

                #[cfg(not(target_arch = "wasm32"))]
                UICommand::ZoomInUi | UICommand::ZoomOutUi | UICommand::ResetUiZoom => true,

                #[cfg(debug_assertions)]
                UICommand::ResetEguiMemory => false,

                #[cfg(debug_assertions)]
                UICommand::ToggleEguiDebugPanel
                | UICommand::DebugTools
                | UICommand::PlayTestSound => true,
            },

            Self::Recording(kind) => match kind {
                RecordingCommandKind::Close
                | RecordingCommandKind::ResetBlueprintToDefault
                | RecordingCommandKind::ResetBlueprintToHeuristic
                | RecordingCommandKind::ResetBlueprint
                | RecordingCommandKind::Save
                | RecordingCommandKind::SaveTimeSelection
                | RecordingCommandKind::SaveBlueprint => false,

                RecordingCommandKind::UndoBlueprintEdit
                | RecordingCommandKind::RedoBlueprintEdit
                | RecordingCommandKind::OpenAddViewOrContainerDialog
                | RecordingCommandKind::ToggleTimePanel
                | RecordingCommandKind::TogglePlayPause
                | RecordingCommandKind::SeekToPreviousEvent
                | RecordingCommandKind::SeekToNextEvent
                | RecordingCommandKind::SeekBackwardShort
                | RecordingCommandKind::SeekForwardShort
                | RecordingCommandKind::SeekBackwardLong
                | RecordingCommandKind::SeekForwardLong
                | RecordingCommandKind::SeekToStart
                | RecordingCommandKind::SeekToEndAndFollow
                | RecordingCommandKind::PlaybackSpeed(_) => true,

                #[cfg(debug_assertions)]
                RecordingCommandKind::ToggleBlueprintInspectionPanel => true,

                // These also copy what they print to the clipboard.
                #[cfg(not(target_arch = "wasm32"))]
                RecordingCommandKind::PrintChunkStore
                | RecordingCommandKind::PrintBlueprintStore
                | RecordingCommandKind::PrintPrimaryCache => false,
            },

            Self::RedapServer(kind) => match kind {
                RedapServerCommandKind::Remove | RedapServerCommandKind::CopyUrlToClipboard => {
                    false
                }
                RedapServerCommandKind::Refresh | RedapServerCommandKind::OpenEditDialog => true,
            },

            Self::Table(kind) => match kind {
                TableCommandKind::ResetBlueprintToDefault => false,
                TableCommandKind::Refresh
                | TableCommandKind::UndoBlueprintEdit
                | TableCommandKind::RedoBlueprintEdit => true,
            },
        }
    }

    /// Pair this command with its target from `env`, making it dispatchable.
    ///
    /// Returns `None` when the command cannot run in `env`: there is no target for it (no active
    /// recording, no selected server, no viewed table), or the target does not allow it (e.g.
    /// editing the built-in catalog).
    pub fn bind(self, env: &CommandEnvironment) -> Option<BoundCommand> {
        match self {
            Self::Ui(cmd) => Some(BoundCommand::Ui(cmd)),
            Self::Recording(kind) => kind.for_environment(env).map(BoundCommand::Recording),
            Self::RedapServer(kind) => kind.for_environment(env).map(BoundCommand::RedapServer),
            Self::Table(kind) => kind.for_environment(env).map(BoundCommand::Table),
        }
    }
}

impl BoundCommand {
    /// The command, without its target.
    pub fn kind(&self) -> CommandKind {
        match self {
            Self::Ui(cmd) => CommandKind::Ui(*cmd),
            Self::Recording(cmd) => CommandKind::Recording(cmd.kind),
            Self::RedapServer(cmd) => CommandKind::RedapServer(cmd.kind),
            Self::Table(cmd) => CommandKind::Table(cmd.kind),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn ids_are_unique_and_round_trip() {
        let mut seen = HashSet::new();
        for kind in CommandKind::all() {
            let id = kind.id();
            assert!(seen.insert(id.clone()), "duplicate command id {id:?}");
            assert_eq!(CommandKind::from_id(&id), Some(kind), "{id:?}");
        }
    }

    /// Debug-only commands are left out, so the snapshot is the same in every build profile.
    #[test]
    fn command_ids() {
        let mut lines: Vec<String> = CommandKind::all()
            .filter(|kind| {
                cfg_select! {
                    debug_assertions => !kind.is_debug_only(),
                    _ => true,
                }
            })
            .map(|kind| format!("{}: {}", kind.id(), kind.tooltip()))
            .collect();
        lines.sort();
        let listing = lines.join("\n");
        insta::assert_snapshot!(listing);
    }
}
