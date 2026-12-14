//! Storage for the state of each `View`.
//!
//! The `Viewer` has ownership of this state and pass it around to users (mainly viewport and
//! selection panel).

use ahash::HashMap;

use re_byte_size::SizeBytes as _;
use re_log_types::StoreId;
use re_types_core::ViewClassIdentifier;

use crate::store_hub::StoreHub;
use crate::view::system_execution_output::VisualizerViewReport;
use crate::{
    AppBlueprintCtx, NeedsRepaint, SystemExecutionOutput, TimeControl, TimeControlUpdateParams,
    ViewClass, ViewId, ViewState, ViewerDiagnostic, VisualizerTypeReport,
};

/// Hold this to act on all previews at once: scrub them all, or play/pause them all.
pub const ALL_PREVIEWS_MODIFIER: egui::Modifiers = egui::Modifiers::COMMAND;

/// How long [`ALL_PREVIEWS_MODIFIER`] must be held before the scrub bars show on all previews.
///
/// Avoids flashing the bars on shortcuts like cmd-V or cmd-tab.
const SCRUB_ALL_DELAY_SECS: f64 = 0.1;

/// How long the scrub bars on all previews take to fade in.
///
/// Short enough to feel responsive, long enough to not pop.
const SCRUB_ALL_FADE_SECS: f64 = 0.15;

/// Combined key of recording store id and view id.
///
/// The same view may be shown for different recordings, and we don't want to share
/// view state between them since it may contain recording-specific data.
type ViewStateKey = (StoreId, ViewId);

#[derive(re_byte_size::SizeBytes)]
pub struct ActivePreview {
    pub time_control: TimeControl,

    /// Whether this one preview plays, apart from the shared play state.
    ///
    /// Set by the play button and by the pointer entering the preview, cleared by the pointer
    /// leaving it and by [`PreviewState::set_playing`].
    pub play_override: Option<bool>,

    /// The timeline that already had its time moved to the start point.
    pub start_point_timeline: Option<re_log_types::TimelineName>,

    /// Whether the preview was drawn since the last [`PreviewState::tick`].
    ///
    /// Only a preview that is being drawn advances its time.
    rendered_last_frame: bool,
}

impl Default for ActivePreview {
    fn default() -> Self {
        Self {
            time_control: TimeControl::preview_time_control(),
            play_override: None,
            start_point_timeline: None,
            rendered_last_frame: false,
        }
    }
}

/// When to show the scrub bars on every preview while cmd is held.
///
/// Each preview reads and updates it, so a value written by one preview is seen by the
/// previews drawn after it in the same frame, and by all previews in the next frame.
#[derive(Clone, Copy, Default, re_byte_size::SizeBytes)]
pub struct ScrubAllState {
    /// When cmd started being held, or `None` if it is not held.
    command_held_since: Option<f64>,

    /// When the scrub bars on all previews started to show, or `None` if they are hidden.
    visible_since: Option<f64>,

    /// The last frame where the pointer was over a preview card.
    card_hovered_frame: Option<u64>,

    /// The last frame where any preview read this state.
    ///
    /// Cmd may be released while no preview is drawn, so state older than that is stale.
    last_used_frame: Option<u64>,

    /// Cmd was held while a scrub bar was hovered or dragged, so show the bars without delay.
    skip_delay: bool,
}

impl ScrubAllState {
    /// Note that the pointer is over a preview card this frame.
    pub fn mark_card_hovered(&mut self, ctx: &egui::Context) {
        self.card_hovered_frame = Some(ctx.cumulative_frame_nr());
    }

    /// How visible the scrub bars on all previews should be, in `0..=1`.
    ///
    /// `scrub_bar_active` is whether this preview's scrub bar is hovered or dragged.
    pub fn opacity(&mut self, ctx: &egui::Context, scrub_bar_active: bool) -> f32 {
        let (now, modifier_held) =
            ctx.input(|i| (i.time, i.modifiers.matches_exact(ALL_PREVIEWS_MODIFIER)));
        let frame_nr = ctx.cumulative_frame_nr();

        let is_stale = self
            .last_used_frame
            .is_some_and(|last_used_frame| last_used_frame + 1 < frame_nr);
        self.last_used_frame = Some(frame_nr);

        if !modifier_held || is_stale {
            *self = Self {
                card_hovered_frame: self.card_hovered_frame,
                last_used_frame: self.last_used_frame,
                ..Default::default()
            };
            return 0.0;
        }

        let held_since = *self.command_held_since.get_or_insert(now);
        self.skip_delay |= scrub_bar_active;

        // The hovered card may be drawn after this one, so also accept the previous frame.
        let any_card_hovered = self
            .card_hovered_frame
            .is_some_and(|hovered_frame| frame_nr <= hovered_frame + 1);
        if !any_card_hovered {
            self.visible_since = None;
            return 0.0;
        }

        let remaining_delay = held_since + SCRUB_ALL_DELAY_SECS - now;
        if !self.skip_delay && 0.0 < remaining_delay {
            ctx.request_repaint_after_secs(remaining_delay as f32);
            return 0.0;
        }

        let visible_since = *self.visible_since.get_or_insert(now);
        let opacity = ((now - visible_since) / SCRUB_ALL_FADE_SECS).clamp(0.0, 1.0) as f32;
        if opacity < 1.0 {
            ctx.request_repaint();
        }
        opacity
    }
}

/// Shared playback state for all preview recordings shown in grid or table cards.
///
/// All active previews have their own [`TimeControl`].
#[derive(Default, re_byte_size::SizeBytes)]
pub struct PreviewState {
    /// Whether every preview plays, as set by the play-all button.
    ///
    /// A single preview can be different from this if its button is pressed or
    /// it started being hovered.
    playing: bool,

    /// The previews that are currently active.
    active_previews: ahash::HashMap<StoreId, ActivePreview>,

    /// URIs that have already been requested.
    pub requested_uris: ahash::HashSet<re_uri::DatasetUri>,

    /// When to show the scrub bars on every preview while cmd is held.
    pub scrub_all: ScrubAllState,
}

impl PreviewState {
    /// Whether every preview plays, as set by the play-all button.
    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Play or pause every preview, including the ones that are not on screen.
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        let play_state = if playing {
            re_sdk_types::blueprint::components::PlayState::Playing
        } else {
            re_sdk_types::blueprint::components::PlayState::Paused
        };
        #[expect(clippy::iter_over_hash_type)] // Each preview is updated independently.
        for preview in self.active_previews.values_mut() {
            preview.play_override = None;
            preview.time_control.set_play_state(None, play_state);
        }
    }

    /// Register a recording as an active preview clip.
    ///
    /// Called each frame by the view renderer when a preview is shown.
    pub fn register_recording(
        &mut self,
        store_id: &StoreId,
        store_bundle: &re_entity_db::StoreBundle,
    ) {
        self.active_previews
            .entry(store_id.clone())
            .or_default()
            .rendered_last_frame = true;

        if let Some(db) = store_bundle.get(store_id)
            && let Some(uri) = db.redap_uri()
        {
            // If we've successfully loaded a uri, we could possibly want to request
            // it again later if it gets GC'ed.
            self.requested_uris.remove(uri);
        }
    }

    /// Remove registrations for recordings that are no longer loaded.
    pub fn cleanup_recordings(&mut self, is_loaded: impl Fn(&StoreId) -> bool) {
        self.active_previews.retain(|id, _| is_loaded(id));
    }

    pub fn tick<'db>(
        &mut self,
        resolve: impl Fn(&StoreId) -> Option<&'db re_entity_db::EntityDb>,
        stable_dt: f32,
    ) -> NeedsRepaint {
        let mut needs_repaint = NeedsRepaint::No;

        #[expect(clippy::iter_over_hash_type)] // Fine here, we're updating each one individually.
        for (id, active_preview) in &mut self.active_previews {
            // Set `rendered_last_frame` to false again, it's set each
            // frame.
            if !std::mem::take(&mut active_preview.rendered_last_frame) {
                continue;
            }

            let Some(db) = resolve(id) else {
                continue;
            };

            let res = active_preview.time_control.update(
                db,
                &TimeControlUpdateParams {
                    stable_dt,
                    more_data_is_streaming_in: false,
                    is_buffering: db.is_buffering(),
                    should_diff_state: false,
                },
                None::<&AppBlueprintCtx<'_>>,
            );

            needs_repaint = needs_repaint.or(res.needs_repaint);
        }

        needs_repaint
    }

    pub fn iter_active_previews(&self) -> impl Iterator<Item = (&StoreId, &ActivePreview)> {
        self.active_previews.iter()
    }

    pub fn iter_active_previews_mut(
        &mut self,
    ) -> impl Iterator<Item = (&StoreId, &mut ActivePreview)> {
        self.active_previews.iter_mut()
    }

    pub fn active_preview(&self, store_id: &StoreId) -> Option<&ActivePreview> {
        self.active_previews.get(store_id)
    }

    /// Whether one preview is playing, `None` if no such preview is registered.
    pub fn is_recording_playing(&self, store_id: &StoreId) -> Option<bool> {
        let play_state = self.active_preview(store_id)?.time_control.play_state();
        Some(play_state == re_sdk_types::blueprint::components::PlayState::Playing)
    }

    pub fn active_preview_mut(&mut self, store_id: &StoreId) -> Option<&mut ActivePreview> {
        self.active_previews.get_mut(store_id)
    }
}

/// The state of a view with the view class it was created for.
#[derive(re_byte_size::SizeBytes)]
struct StoredViewState {
    class: ViewClassIdentifier,
    state: Box<dyn ViewState>,
}

/// State for the `View`s that persists across frames but otherwise
/// is not saved.
#[derive(Default, re_byte_size::SizeBytes)]
pub struct ViewStates {
    states: HashMap<ViewStateKey, StoredViewState>,

    /// List of all errors that occurred in visualizers of this view.
    ///
    /// This is cleared out each frame and populated after all visualizers have been executed.
    // TODO(andreas): Would be nice to bundle this with `ViewState` by making `ViewState` a struct containing errors & generic data.
    // But at point of writing this causes too much needless churn.
    visualizer_reports: HashMap<ViewStateKey, VisualizerViewReport>,

    /// Reports about each view as a whole.
    ///
    /// Each view replaces its reports after rendering, so title-bar UI reads the reports emitted during the preceding frame.
    view_reports: HashMap<ViewStateKey, Vec<ViewerDiagnostic>>,

    // TODO(isse): Should we have one preview state per table/dataset?
    /// Playback state shared across all preview recordings shown in grid/table cards.
    pub preview_state: Option<PreviewState>,
}

impl re_byte_size::MemUsageTreeCapture for ViewStates {
    fn capture_mem_usage_tree(&self) -> re_byte_size::MemUsageTree {
        let Self {
            states,
            visualizer_reports,
            view_reports,
            preview_state,
        } = self;

        let mut state_sizes = states
            .iter()
            .map(|((store_id, view_id), stored)| {
                (
                    format!("{store_id:?}/{view_id:?}"),
                    stored.state.total_size_bytes(),
                )
            })
            .collect::<Vec<_>>();
        state_sizes.sort_by(|(lhs, _), (rhs, _)| lhs.cmp(rhs));

        let mut states_node = re_byte_size::MemUsageNode::default();
        for (name, size_bytes) in state_sizes {
            states_node.add(name, size_bytes);
        }

        let mut node = re_byte_size::MemUsageNode::default();
        node.add("states", states_node.into_tree());
        node.add("visualizer_reports", visualizer_reports.heap_size_bytes());
        node.add("view_reports", view_reports.heap_size_bytes());
        node.add("preview", preview_state.heap_size_bytes());
        node.with_total_size_bytes(self.total_size_bytes())
    }
}

impl ViewStates {
    /// Returns the preview's own cursor if the preview is registered and the viewer rendered
    /// the store as a preview in the previous frame. Otherwise returns `None`.
    pub fn preview_time_control(&self, hub: &StoreHub, store_id: &StoreId) -> Option<&TimeControl> {
        if !hub.was_short_lived(store_id) {
            return None;
        }
        Some(
            &self
                .preview_state
                .as_ref()?
                .active_preview(store_id)?
                .time_control,
        )
    }

    /// The mutable counterpart of [`Self::preview_time_control`].
    pub fn preview_time_control_mut(
        &mut self,
        hub: &StoreHub,
        store_id: &StoreId,
    ) -> Option<&mut TimeControl> {
        if !hub.was_short_lived(store_id) {
            return None;
        }
        Some(
            &mut self
                .preview_state
                .as_mut()?
                .active_preview_mut(store_id)?
                .time_control,
        )
    }

    /// Returns the state of the view, or `None` if there is none or it was created for another
    /// view class.
    pub fn get(
        &self,
        store_id: &StoreId,
        view_id: ViewId,
        view_class: &dyn ViewClass,
    ) -> Option<&dyn ViewState> {
        self.states
            .get(&(store_id.clone(), view_id))
            .filter(|stored| stored.class == view_class.class_identifier())
            .map(|stored| stored.state.as_ref())
    }

    /// Returns the state of the view, and creates a new one if there is none or it was created
    /// for another view class.
    pub fn get_mut_or_create(
        &mut self,
        store_id: &StoreId,
        view_id: ViewId,
        view_class: &dyn ViewClass,
    ) -> &mut dyn ViewState {
        let class = view_class.class_identifier();
        let stored = self
            .states
            .entry((store_id.clone(), view_id))
            .or_insert_with(|| StoredViewState {
                class,
                state: view_class.new_state(),
            });
        if stored.class != class {
            *stored = StoredViewState {
                class,
                state: view_class.new_state(),
            };
        }
        stored.state.as_mut()
    }

    /// Creates a state for the view if there is none or it was created for another view class.
    pub fn ensure_state_exists(
        &mut self,
        store_id: &StoreId,
        view_id: ViewId,
        view_class: &dyn ViewClass,
    ) {
        self.get_mut_or_create(store_id, view_id, view_class);
    }

    /// Removes all previously stored visualizer reports.
    pub fn reset_visualizer_reports(&mut self) {
        self.visualizer_reports.clear();
    }

    /// Adds visualizer reports from a system execution output for a given view.
    pub fn add_visualizer_reports_from_output(
        &mut self,
        store_id: &StoreId,
        view_id: ViewId,
        system_output: &SystemExecutionOutput,
    ) {
        let per_visualizer_reports = self
            .visualizer_reports
            .entry((store_id.clone(), view_id))
            .or_default();

        per_visualizer_reports.extend(system_output.visualizer_execution_output.iter().filter_map(
            |(id, result)| VisualizerTypeReport::from_result(result).map(|error| (*id, error)),
        ));
    }

    /// Access latest visualizer reports (warnings and errors) for a given view.
    pub fn per_visualizer_type_reports(
        &self,
        store_id: &StoreId,
        view_id: ViewId,
    ) -> Option<&VisualizerViewReport> {
        self.visualizer_reports.get(&(store_id.clone(), view_id))
    }

    /// Replaces the reports emitted by the view as a whole.
    pub fn set_view_reports(
        &mut self,
        store_id: &StoreId,
        view_id: ViewId,
        reports: Vec<ViewerDiagnostic>,
    ) {
        let key = (store_id.clone(), view_id);
        if reports.is_empty() {
            self.view_reports.remove(&key);
        } else {
            self.view_reports.insert(key, reports);
        }
    }

    /// Access the latest reports emitted by the view as a whole.
    pub fn view_reports(&self, store_id: &StoreId, view_id: ViewId) -> &[ViewerDiagnostic] {
        self.view_reports
            .get(&(store_id.clone(), view_id))
            .map_or(&[], Vec::as_slice)
    }

    /// Every diagnostic for a view: the view's own reports followed by those of its visualizers.
    pub fn all_reports(
        &self,
        store_id: &StoreId,
        view_id: ViewId,
    ) -> impl Iterator<Item = &ViewerDiagnostic> {
        let visualizer_reports = self
            .per_visualizer_type_reports(store_id, view_id)
            .into_iter()
            .flat_map(|reports| reports.values())
            .flat_map(VisualizerTypeReport::diagnostics);
        std::iter::chain(
            self.view_reports(store_id, view_id).iter(),
            visualizer_reports,
        )
    }
}

#[cfg(test)]
mod tests {
    use re_chunk_store::MissingChunkReporter;
    use re_log_types::{StoreId, StoreKind};
    use re_types_core::ViewClassIdentifier;

    use super::ViewStates;
    use crate::{
        SystemExecutionOutput, ViewClass, ViewClassRegistryError, ViewClassUiOutput, ViewId,
        ViewQuery, ViewSpawnHeuristics, ViewState, ViewStateExt as _, ViewSystemExecutionError,
        ViewSystemRegistrator, ViewerContext,
    };

    #[derive(Default)]
    struct CounterState(u32);

    impl ViewState for CounterState {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }

        fn heap_size_bytes(&self) -> u64 {
            0
        }
    }

    /// A view class whose identifier depends on `ID`.
    #[derive(Default)]
    struct CounterView<const ID: u8>;

    impl<const ID: u8> ViewClass for CounterView<ID> {
        fn identifier() -> ViewClassIdentifier {
            if ID == 0 { "A".into() } else { "B".into() }
        }

        fn display_name(&self) -> &'static str {
            "Counter"
        }

        fn help(&self, _os: egui::os::OperatingSystem) -> re_ui::Help {
            re_ui::Help::new("Counter")
        }

        fn on_register(
            &self,
            _system_registry: &mut ViewSystemRegistrator<'_>,
        ) -> Result<(), ViewClassRegistryError> {
            Ok(())
        }

        fn new_state(&self) -> Box<dyn ViewState> {
            Box::<CounterState>::default()
        }

        fn spawn_heuristics(
            &self,
            _ctx: &ViewerContext<'_>,
            _spawn_context: crate::ViewSpawnContext,
        ) -> ViewSpawnHeuristics {
            ViewSpawnHeuristics::empty()
        }

        fn ui(
            &self,
            _ctx: &ViewerContext<'_>,
            _missing_chunk_reporter: &MissingChunkReporter,
            _ui: &mut egui::Ui,
            _state: &mut dyn ViewState,
            _query: &ViewQuery<'_>,
            _system_output: SystemExecutionOutput,
        ) -> Result<ViewClassUiOutput, ViewSystemExecutionError> {
            Ok(ViewClassUiOutput::default())
        }
    }

    /// A view keeps its state while its class stays the same, and gets a new state when its
    /// class changes. `get` only returns a state that was created for the class it is given.
    #[test]
    fn state_follows_view_class() {
        let mut view_states = ViewStates::default();
        let store_id = StoreId::random(StoreKind::Recording, "test_app");
        let view_id = ViewId::random();
        let class_a: &dyn ViewClass = &CounterView::<0>;
        let class_b: &dyn ViewClass = &CounterView::<1>;

        let mut counter = |class: &dyn ViewClass| {
            let state = view_states
                .get_mut_or_create(&store_id, view_id, class)
                .downcast_mut::<CounterState>()
                .unwrap();
            state.0 += 1;
            state.0
        };

        assert_eq!(counter(class_a), 1);
        assert_eq!(counter(class_a), 2);
        assert_eq!(counter(class_b), 1);
        assert_eq!(counter(class_a), 1);

        assert!(view_states.get(&store_id, view_id, class_a).is_some());
        assert!(view_states.get(&store_id, view_id, class_b).is_none());
    }
}
