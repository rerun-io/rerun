use std::panic::Location;

use crate::{
    BoundCommand, RecordingCommand, RecordingCommandSender, RedapServerCommand, TableCommand,
};
use re_chunk::ChunkId;
use re_chunk::EntityPath;
use re_chunk_store::external::re_chunk::Chunk;
use re_data_source::LogDataSource;
use re_log_channel::LogReceiver;
use re_log_types::StoreId;
use re_ui::{UICommand, UICommandSender};

use crate::time_control::TimeControlCommand;
use crate::{AuthContext, RecordingOrLocalTable, Route, ScreenshotTarget, ViewId};

// ----------------------------------------------------------------------------

/// Commands used by internal system components
// TODO(jleibs): Is there a better crate for this?
#[derive(strum_macros::IntoStaticStr)]
pub enum SystemCommand {
    /// Make this the active application.
    ActivateApp(re_log_types::ApplicationId),

    /// Close this app and all its recordings.
    CloseApp(re_log_types::ApplicationId),

    /// Load data from a given data source.
    ///
    /// Will not load any new data if the source is already one of the active data sources.
    LoadDataSource(LogDataSource),

    /// Drop this value once every command queued before it has run.
    ///
    /// Keeps something alive, such as a registration guard, until the commands it stands for
    /// have taken effect rather than merely been queued.
    DropAfterQueuedCommands(Box<dyn std::any::Any + Send>),

    /// Add a new receiver for log messages.
    AddReceiver(LogReceiver),

    /// Add a new server to the redap browser.
    AddRedapServer(re_uri::Origin),

    /// Expand the blueprint panel on routes that have no blueprint, such as the redap browser.
    ///
    /// The panel state stored in a blueprint stays unchanged.
    ExpandFallbackBlueprintPanel,

    /// Refresh the whole catalog (all datasets & tables) of an already-known redap server.
    RefreshRedapServer(re_uri::Origin),

    /// Refresh the contents of a single entry (dataset or table) on a redap server.
    RefreshRedapEntry {
        origin: re_uri::Origin,
        entry_id: re_log_types::EntryId,
    },

    /// Remove a server from the redap browser and clean up associated blueprints.
    RemoveRedapServer(re_uri::Origin),

    /// Stream every segment of a dataset that the viewer already has again.
    ///
    /// Use this when something streamed with a segment changed, such as the dataset's assets.
    ReloadDatasetSegments {
        origin: re_uri::Origin,
        dataset_id: re_log_types::EntryId,
        unregistered_asset: Option<re_types_core::SegmentId>,
    },

    /// Open a modal to edit this redap server.
    EditRedapServerModal(EditRedapServerModalCommand),

    /// A command acting on a specific redap server,
    /// e.g. from the command palette or a server context menu.
    RedapServer(RedapServerCommand),

    /// A command acting on a specific redap entry (dataset or table),
    /// e.g. from the command palette or a keyboard shortcut.
    Table(TableCommand),

    /// Give a table an active blueprint if it has none yet, the way showing the table does.
    EnsureTableBlueprint(re_uri::TableReference),

    /// Give the application of a recording an active blueprint if it has none yet, the way
    /// showing the recording does.
    EnsureRecordingBlueprint(StoreId),

    /// Make a blueprint of a catalog dataset the active blueprint of an application.
    ///
    /// The blueprint is streamed from the server first if the viewer doesn't have all of it. A
    /// streamed blueprint becomes active once its stream ends, unless another blueprint of the
    /// application was picked or reset by then. The cached copy of the blueprint becomes active
    /// if there is one, and otherwise a new clone of it.
    ActivateDatasetBlueprint {
        application_id: re_log_types::ApplicationId,
        origin: re_uri::Origin,
        blueprint_dataset: re_log_types::EntryId,
        blueprint_segment: re_types_core::SegmentId,
    },

    /// Activates the setting route.
    OpenSettings,

    /// Open the agent panel, and send `prompt` in a new conversation that preselects `model`.
    TriggerPrompt {
        model: re_agent_tools::ModelPreselect,
        prompt: String,
    },

    /// Activates the chunk store route.
    OpenChunkStoreBrowser {
        store_id: Option<StoreId>,
        selected_chunk: Option<ChunkId>,
    },

    SetRoute(Route),

    /// Sets the route to what it is at startup.
    ResetRoute,

    /// Restores the route hidden by the current loading screen.
    ///
    /// Does nothing if there is no loading screen active.
    ReturnFromLoading,

    /// Reset the `Viewer` to the default state
    ResetViewer,

    /// Let the web views of this blueprint load pages until the viewer restarts.
    TrustBlueprint(StoreId),

    /// Clear the active blueprint.
    ///
    /// This may have two outcomes:
    /// - If a default blueprint is set, it will be used.
    /// - Otherwise, the heuristics will be enabled.
    ///
    /// To force using the heuristics, use [`Self::ClearActiveBlueprintAndEnableHeuristics`].
    ///
    /// UI note: because of the above ambiguity, controls for this command should only be enabled if
    /// a default blueprint is set or the behavior is explicitly explained.
    ClearActiveBlueprint,

    /// Clear the active blueprint and enable heuristics.
    ///
    /// The final outcome of this is to set the active blueprint to the heuristics. This command
    /// does not affect the default blueprint if any was set.
    ClearActiveBlueprintAndEnableHeuristics,

    /// Make the heuristic blueprint the active blueprint of an application.
    ///
    /// The blueprint with the local cache entry of the application becomes active if there is
    /// one, and otherwise the heuristics generate a new blueprint. No cache entry is deleted.
    ActivateHeuristicBlueprint(re_log_types::ApplicationId),

    /// Discard all changes to the active blueprint.
    ///
    /// The active blueprint becomes a new clone of the blueprint it was cloned from. If it wasn't
    /// cloned from one, the heuristics generate a new blueprint.
    ResetActiveBlueprint,

    /// Close a [`RecordingOrLocalTable`] and free its memory.
    CloseRecordingOrTable(RecordingOrLocalTable),

    /// Close all stores and show the welcome screen again.
    CloseAllEntries,

    /// Add more data to a store (blueprint or recording).
    ///
    /// Edit recordings with case: we generally regard recordings as immutable.
    ///
    /// Instead of using this directly, consider using `save_blueprint_archetype` or similar.
    AppendToStore {
        /// The store to append to.
        ///
        /// For blueprints, this should generally be the currently selected blueprint.
        store_id: StoreId,

        /// The chunks to append.
        chunks: Vec<Chunk>,

        /// Whether the heuristics wrote the chunks.
        ///
        /// A blueprint that isn't edited stays that way when it gets chunks from the heuristics.
        from_heuristics: bool,
    },

    UndoBlueprint {
        blueprint_id: StoreId,
    },
    RedoBlueprint {
        blueprint_id: StoreId,
    },

    /// Drop a specific entity from a store.
    ///
    /// Also drops all recursive children.
    DropEntity {
        /// The store to drop the entity from.
        ///
        /// This should generally be the currently selected blueprint
        /// but is tracked manually to ensure self-consistency if the blueprint
        /// is both modified and changed in the same frame.
        store_id: StoreId,

        /// The entity to drop.
        entity_path: EntityPath,
    },

    /// Show a timeline of the blueprint data.
    #[cfg(debug_assertions)]
    EnableInspectBlueprintTimeline(bool),

    /// Navigate to time/entities/anchors/etc. that are set in a [`re_uri::Fragment`].
    SetUrlFragment {
        store_id: StoreId,
        fragment: re_uri::Fragment,
    },

    /// Copies the given url to the clipboard.
    ///
    /// On web this adds the viewer url as the base url.
    CopyViewerUrl(String),

    /// Set the item selection.
    SetSelection(SetSelection),

    TimeControlCommands {
        /// `None` targets the active recording at the time the command runs (not at the time it is submitted!).
        store_id: Option<StoreId>,

        /// Reports the cursor state at this batch’s position in the queue, or an error.
        /// Successful replies wait until queued commands have run.
        reply: Option<re_log_channel::ViewerControlReply>,

        /// Commands run in order. An empty batch reads the cursor without initializing playback.
        time_commands: Vec<TimeControlCommand>,
    },

    /// Sets the focus to the given item.
    ///
    /// The focused item is cleared out every frame.
    /// Focusing is triggered either explicitly by ui-elements saying so
    /// or by double-clicking on a button representing an item.
    ///
    /// Unlike item selection, item focusing is not global state.
    /// It may however have stateful effects in certain views,
    /// e.g. the 3D view may follow the last focused item as it moves,
    /// or a frame may be highlighted for a few frames.
    ///
    /// Just like selection highlighting, the exact behavior of focusing is up to the receiving views.
    SetFocus(crate::FocusTarget),

    /// Show a notification to the user
    ShowNotification(re_ui::notifications::Notification),

    /// Start polling a texture we're reading back from the gpu.
    /// Then depending on the given action either:
    /// - Prompt the user to save a png of the texture.
    /// - Copy the png to the clipboard.
    ReadbackAndSaveTexture {
        texture: re_renderer::texture_readback::TextureReadbackId,
        action: DownloadAction,
    },

    /// Add a task, run on a background thread, that saves something to disk.
    #[cfg(not(target_arch = "wasm32"))]
    FileSaver(Box<dyn FnOnce() -> anyhow::Result<std::path::PathBuf> + Send + 'static>),

    /// Notify about authentication changes.
    OnAuthChanged(Option<AuthContext>),

    /// Set authentication credentials from an external source.
    SetAuthCredentials {
        access_token: String,
        email: String,
    },

    /// Logout from Rerun DB
    Logout,

    /// Save a screenshot to a file.
    SaveScreenshot {
        /// Where to save the screenshot.
        target: ScreenshotTarget,

        /// Optional view id to screenshot a specific view.
        /// If None, screenshots the entire viewer.
        view_id: Option<ViewId>,

        /// Whether to show a user-facing notification (info toast) when the screenshot is done.
        notify: bool,
    },

    /// Run one operation of the `ViewerControlService` API, defined by `viewer_control.proto`.
    ///
    /// Use it to call the API from inside the viewer, such as from a view.
    /// The viewer runs it the same way as a request from a gRPC client.
    ViewerControl {
        request: re_protos::viewer_control::v1alpha1::ViewerControlRequest,

        /// Gets the response, or why the operation failed. May be called in a later frame.
        on_done: re_log_channel::UiCallback<
            Result<
                re_protos::viewer_control::v1alpha1::ViewerControlResponse,
                re_log_channel::ViewerControlError,
            >,
        >,
    },
}

impl SystemCommand {
    pub fn clear_selection() -> Self {
        Self::set_selection(crate::ItemCollection::default())
    }

    pub fn set_selection(selection: impl Into<SetSelection>) -> Self {
        Self::SetSelection(selection.into())
    }
}

/// What to do with a download.
pub enum DownloadAction {
    CopyToClipboard,
    Save,
}

/// What triggered this item to be selected?
///
/// See [`crate::ViewerContext::handle_select_focus_sync`] why this is useful.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionSource {
    ListItemNavigation,
    Other,
}

pub struct SetSelection {
    pub selection: crate::ItemCollection,
    pub source: SelectionSource,
}

impl SetSelection {
    pub fn new(selection: impl Into<crate::ItemCollection>) -> Self {
        Self {
            selection: selection.into(),
            source: SelectionSource::Other,
        }
    }

    pub fn with_source(mut self, source: SelectionSource) -> Self {
        self.source = source;
        self
    }
}

impl<T: Into<crate::ItemCollection>> From<T> for SetSelection {
    fn from(selection: T) -> Self {
        Self {
            selection: selection.into(),
            source: SelectionSource::Other,
        }
    }
}

impl SystemCommand {
    /// A short debug name for this command.
    pub fn debug_name(&self) -> &'static str {
        self.into()
    }
}

impl std::fmt::Debug for SystemCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // not all variant contents can be made `Debug`, so we only output the variant name
        f.write_str(self.into())
    }
}

/// Interface for sending [`SystemCommand`] messages.
pub trait SystemCommandSender {
    fn send_system(&self, command: SystemCommand);
}

// ----------------------------------------------------------------------------

pub type StaticLocation = &'static Location<'static>;

/// Sender that queues up the execution of commands.
#[derive(Clone)]
pub struct CommandSender {
    system_sender: crossbeam::channel::Sender<(StaticLocation, SystemCommand)>,
    ui_sender: crossbeam::channel::Sender<UICommand>,
    recording_sender: crossbeam::channel::Sender<RecordingCommand>,
}

/// Receiver for the [`CommandSender`]
pub struct CommandReceiver {
    system_receiver: crossbeam::channel::Receiver<(StaticLocation, SystemCommand)>,
    ui_receiver: crossbeam::channel::Receiver<UICommand>,
    recording_receiver: crossbeam::channel::Receiver<RecordingCommand>,
}

impl CommandReceiver {
    /// Receive a [`SystemCommand`] to be executed if any is queued.
    ///
    /// Includes where it was sent from.
    pub fn recv_system(&self) -> Option<(StaticLocation, SystemCommand)> {
        // The only way this can fail (other than being empty)
        // is if the sender has been dropped.
        self.system_receiver.try_recv().ok()
    }

    /// Receive a [`UICommand`] to be executed if any is queued.
    pub fn recv_ui(&self) -> Option<UICommand> {
        // The only way this can fail (other than being empty)
        // is if the sender has been dropped.
        self.ui_receiver.try_recv().ok()
    }

    /// Receive a [`RecordingCommand`] to be executed if any is queued.
    pub fn recv_recording(&self) -> Option<RecordingCommand> {
        // The only way this can fail (other than being empty)
        // is if the sender has been dropped.
        self.recording_receiver.try_recv().ok()
    }

    /// Has every command sent so far been received?
    pub fn is_empty(&self) -> bool {
        let Self {
            system_receiver,
            ui_receiver,
            recording_receiver,
        } = self;
        system_receiver.is_empty() && ui_receiver.is_empty() && recording_receiver.is_empty()
    }
}

/// Creates a new command channel.
pub fn command_channel() -> (CommandSender, CommandReceiver) {
    // We need an unbounded channel here, because we often send messages on the same
    // thread as we receive them on (the main GUI thread).
    #![cfg_attr(not(target_arch = "wasm32"), expect(clippy::disallowed_methods))]
    let (system_sender, system_receiver) = crossbeam::channel::unbounded();
    let (ui_sender, ui_receiver) = crossbeam::channel::unbounded();
    let (recording_sender, recording_receiver) = crossbeam::channel::unbounded();
    (
        CommandSender {
            system_sender,
            ui_sender,
            recording_sender,
        },
        CommandReceiver {
            system_receiver,
            ui_receiver,
            recording_receiver,
        },
    )
}

// ----------------------------------------------------------------------------

impl SystemCommandSender for CommandSender {
    /// Send a command to be executed.
    #[track_caller]
    fn send_system(&self, command: SystemCommand) {
        // The only way this can fail is if the receiver has been dropped.
        re_quota_channel::send_crossbeam(&self.system_sender, (Location::caller(), command)).ok();
    }
}

impl UICommandSender for CommandSender {
    /// Send a command to be executed.
    fn send_ui(&self, command: UICommand) {
        // The only way this can fail is if the receiver has been dropped.
        re_quota_channel::send_crossbeam(&self.ui_sender, command).ok();
    }
}

impl RecordingCommandSender for CommandSender {
    /// Send a command to be executed.
    fn send_recording_command(&self, command: RecordingCommand) {
        // The only way this can fail is if the receiver has been dropped.
        re_quota_channel::send_crossbeam(&self.recording_sender, command).ok();
    }
}

impl crate::RedapServerCommandSender for CommandSender {
    fn send_redap_server_command(&self, command: RedapServerCommand) {
        self.send_system(SystemCommand::RedapServer(command));
    }
}

impl crate::TableCommandSender for CommandSender {
    fn send_table_command(&self, command: TableCommand) {
        self.send_system(SystemCommand::Table(command));
    }
}

impl CommandSender {
    /// Send a command of any type to be executed.
    pub fn send_command(&self, command: BoundCommand) {
        use crate::{RedapServerCommandSender as _, TableCommandSender as _};

        match command {
            BoundCommand::Ui(cmd) => self.send_ui(cmd),
            BoundCommand::Recording(cmd) => self.send_recording_command(cmd),
            BoundCommand::RedapServer(cmd) => self.send_redap_server_command(cmd),
            BoundCommand::Table(cmd) => self.send_table_command(cmd),
        }
    }
}

/// Command to open the edit redap server modal.
///
/// This exists as a separate struct to make it convenient to funnel it through the redap browser
/// command system.
#[derive(Debug)]
pub struct EditRedapServerModalCommand {
    /// Which server should be edited?
    pub origin: re_uri::Origin,

    /// Provide a custom url to open when the server was successfully edited.
    ///
    /// By default, the server dataset table is opened.
    pub open_on_success: Option<String>,

    /// Optional custom title for the modal.
    pub title: Option<String>,
}

impl EditRedapServerModalCommand {
    pub fn new(origin: re_uri::Origin) -> Self {
        Self {
            origin,
            open_on_success: None,
            title: None,
        }
    }
}
