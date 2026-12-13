use std::any::TypeId;
use std::collections::BTreeMap;
use std::collections::HashMap;

use arrow::datatypes::DataType;
use parking_lot::Mutex;
use re_chunk_store::MissingChunkReporter;
use vec1::Vec1;

use re_chunk::ArchetypeName;
use re_sdk_types::blueprint::components::VisualizerInstructionId;
use re_sdk_types::{ComponentDescriptor, ComponentIdentifier, ViewClassIdentifier};

use crate::{
    AnnotationContextQuery, BufferAndFormatConstraint, SingleRequiredComponentConstraint,
    ViewContext, ViewContextCollection, ViewQuery, ViewSystemExecutionError, ViewSystemIdentifier,
    ViewerDiagnostic, ViewerReportSeverity, VisualizabilityConstraints,
};

/// Selects a cast destination after the component selector or source combination.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum ComponentCastRule {
    /// Cast every source to this datatype.
    Fixed(&'static DataType),

    /// Cast listed source datatypes and leave all other datatypes unchanged.
    BySource(&'static BTreeMap<DataType, DataType>),
}

impl ComponentCastRule {
    /// Returns `None` when the source should pass through unchanged.
    pub fn datatype_for(self, source: &DataType) -> Option<&'static DataType> {
        match self {
            Self::Fixed(target) => Some(target),
            Self::BySource(targets) => targets.get(source),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SortedComponentSet(linked_hash_map::LinkedHashMap<ComponentDescriptor, ()>);

impl SortedComponentSet {
    pub fn insert(&mut self, k: ComponentDescriptor) -> Option<()> {
        self.0.insert(k, ())
    }

    pub fn extend(&mut self, iter: impl IntoIterator<Item = ComponentDescriptor>) {
        self.0.extend(iter.into_iter().map(|k| (k, ())));
    }

    pub fn iter(&self) -> linked_hash_map::Keys<'_, ComponentDescriptor, ()> {
        self.0.keys()
    }

    pub fn contains(&self, k: &ComponentDescriptor) -> bool {
        self.0.contains_key(k)
    }
}

impl FromIterator<ComponentDescriptor> for SortedComponentSet {
    fn from_iter<I: IntoIterator<Item = ComponentDescriptor>>(iter: I) -> Self {
        Self(iter.into_iter().map(|k| (k, ())).collect())
    }
}

// TODO(grtlr): Eventually we will want to hide these fields to prevent visualizers doing too much shenanigans.
pub struct VisualizerQueryInfo {
    /// This is not required, but if it is found, it is a strong indication that this
    /// system should be active (if also the `required_components` are found).
    ///
    /// This information results in the "indicated visualizer" list.
    pub relevant_archetype: Option<ArchetypeName>,

    /// Returns the minimal set of components that the system _requires_ in order to be instantiated.
    pub constraints: VisualizabilityConstraints,

    /// Returns the list of components that the system _queries_.
    ///
    /// Must include required components.
    /// Order should reflect order in archetype docs & user code as well as possible.
    ///
    /// We use this to determine which components should be shown in the UI.
    pub queried: SortedComponentSet,

    /// Cast overrides keyed by target component. Without a rule, remappings use the registered datatype.
    pub component_cast_rules: nohash_hasher::IntMap<ComponentIdentifier, ComponentCastRule>,

    /// Optional annotation-context processing applied to blueprint-resolved query results.
    pub annotation_context: Option<AnnotationContextQuery>,
}

impl VisualizerQueryInfo {
    /// Creates a query info for a visualizer that requires both a buffer and a format component.
    ///
    /// Both components have to be part of the queried components.
    /// See [`BufferAndFormatConstraint`] for more details.
    pub fn buffer_and_format<Buffer: re_sdk_types::Component, Format: re_sdk_types::Component>(
        buffer_descriptor: &ComponentDescriptor,
        format_descriptor: &ComponentDescriptor,
        all_queried_components: &[ComponentDescriptor],
    ) -> Self {
        let query_info = Self {
            relevant_archetype: format_descriptor.archetype,
            constraints: BufferAndFormatConstraint::new::<Buffer, Format>(
                buffer_descriptor,
                format_descriptor,
            )
            .into(),
            component_cast_rules: Default::default(),
            queried: all_queried_components.iter().cloned().collect(),
            annotation_context: None,
        };

        re_log::debug_assert!(
            query_info
                .queried
                .iter()
                .any(|desc| desc == buffer_descriptor),
            "The buffer component must be part of the queried components."
        );
        re_log::debug_assert!(
            query_info
                .queried
                .iter()
                .any(|desc| desc == format_descriptor),
            "The format component must be part of the queried components."
        );

        query_info
    }

    /// Creates a query info for a visualizer that requires a single component.
    ///
    /// The target component has to be part of the queried components.
    /// See [`SingleRequiredComponentConstraint`] for more details.
    pub fn single_required_component<C: re_sdk_types::Component>(
        target_component_descriptor: &ComponentDescriptor,
        all_queried_components: &[ComponentDescriptor],
    ) -> Self {
        let query_info = Self {
            relevant_archetype: target_component_descriptor.archetype,
            constraints: SingleRequiredComponentConstraint::new::<C>(target_component_descriptor)
                .into(),
            component_cast_rules: Default::default(),
            queried: all_queried_components.iter().cloned().collect(),
            annotation_context: None,
        };

        re_log::debug_assert!(
            query_info
                .queried
                .iter()
                .any(|desc| desc == target_component_descriptor),
            "The required component must be part of the queried components."
        );

        query_info
    }

    pub fn empty() -> Self {
        Self {
            relevant_archetype: Default::default(),
            constraints: VisualizabilityConstraints::None,
            queried: SortedComponentSet::default(),
            component_cast_rules: Default::default(),
            annotation_context: None,
        }
    }

    /// Requests annotation-context resolution for selected component slots.
    #[must_use]
    pub fn with_annotation_context(mut self, query: AnnotationContextQuery) -> Self {
        self.annotation_context = Some(query);
        self
    }

    /// Returns the component _identifiers_ for all queried components.
    pub fn queried_components(&self) -> impl Iterator<Item = ComponentIdentifier> {
        self.queried.iter().map(|desc| desc.component)
    }
}

/// Contextual information about where/why a diagnostic occurred.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub struct VisualizerReportContext {
    /// The component that caused the issue (if applicable).
    ///
    /// In presence of mappings this is the target mapping, i.e. the visualizer's "slot name".
    pub component: Option<ComponentIdentifier>,

    /// Additional free-form context
    pub extra: Option<String>,
}

/// A diagnostic message (error or warning) from a visualizer for a single instruction.
///
/// Collected into [`crate::VisualizerTypeReport::PerInstructionReport`].
///
/// # Sub-types of per-instruction failures
///
/// * **Cross-component / "global" reason** — the entity can't be shown for a reason
///   not tied to one component (e.g. a broken transform chain, `Pinhole` interplay).
///   In this case [`context.component`](VisualizerReportContext::component) is `None`.
///
/// * **A specific component didn't make sense**
///   ([`context.component`](VisualizerReportContext::component) is `Some`):
///   - *Selector failure* — the component mapping/selector couldn't resolve:
///     the referenced component doesn't exist, the jq selector string is syntactically
///     invalid, or it points at something that doesn't exist.
///   - *Bad data* — the selector resolved, but the resulting data is malformed,
///     has an unexpected type, or is otherwise unusable.
///
/// For a high-level failure handling overview, see the `re_viewer` crate documentation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub struct VisualizerInstructionReport {
    pub diagnostic: ViewerDiagnostic,
    pub context: VisualizerReportContext,
}

/// Result of running [`VisualizerSystem::execute`].
///
/// Contains two kinds of output:
/// - [`Self::draw_data`]: GPU render commands, queued by the view for rendering.
/// - Typed visualizer data: CPU-side typed data read back by the view's own code
///   (picking, labels, bounding boxes, camera info, plot series, etc.);
///   see [`Self::with_visualizer_data`].
#[derive(Default)]
pub struct VisualizerExecutionOutput {
    /// GPU render commands produced by the visualizer.
    ///
    /// It's the view's responsibility to queue this data for rendering.
    pub draw_data: Vec<re_renderer::QueueableDrawData>,

    /// The view class this visualizer has affinity to, i.e. the value returned by
    /// [`VisualizerSystem::affinity`].
    ///
    /// Populated automatically by the execution framework after calling [`VisualizerSystem::execute`].
    pub affinity: Option<ViewClassIdentifier>,

    /// Per-instruction diagnostics (errors and warnings) encountered during execution.
    ///
    /// Shown in the UI for the respective visualizer instruction.
    /// For errors that prevent any visualization at all, return a
    /// [`ViewSystemExecutionError`] instead.
    ///
    /// Mutex-protected to allow parallel appending across instructions.
    pub reports_per_instruction:
        Mutex<BTreeMap<VisualizerInstructionId, Vec1<VisualizerInstructionReport>>>,

    /// Used to indicate that some chunks were missing
    missing_chunk_reporter: MissingChunkReporter,

    /// CPU-side typed data produced by the visualizer for consumption by the view.
    ///
    /// Keyed by type — each type can appear at most once. A visualizer can store multiple
    /// independent values of different types (e.g. both `SpatialViewVisualizerData` and
    /// a visualizer-specific output struct).
    ///
    /// Use [`Self::with_visualizer_data`] to store and [`crate::SystemExecutionOutput::visualizer_data`]
    /// or [`crate::SystemExecutionOutput::iter_visualizer_data`] to retrieve.
    visualizer_data: HashMap<TypeId, Box<dyn std::any::Any + Send + Sync>>,
}

impl VisualizerExecutionOutput {
    /// Indicate that the view should show a loading indicator because data is missing.
    pub fn set_missing_chunks(&self) {
        self.missing_chunk_reporter.report_missing_chunk();
    }

    /// Were any required chunks missing?
    pub fn any_missing_chunks(&self) -> bool {
        self.missing_chunk_reporter.any_missing()
    }

    /// Can be used to report missing chunks.
    pub fn missing_chunk_reporter(&self) -> &MissingChunkReporter {
        &self.missing_chunk_reporter
    }

    /// Report a message for a visualizer instruction with the given severity but no component context.
    ///
    /// Use [`Self::report`] instead when component-specific context is available.
    pub fn report_unspecified_source(
        &self,
        instruction_id: VisualizerInstructionId,
        severity: ViewerReportSeverity,
        summary: impl Into<String>,
    ) {
        self.report(
            instruction_id,
            VisualizerInstructionReport {
                diagnostic: ViewerDiagnostic {
                    severity,
                    summary: summary.into(),
                    details: None,
                },
                context: VisualizerReportContext::default(),
            },
        );
    }

    /// Report a detailed diagnostic for a visualizer instruction.
    pub fn report(
        &self,
        instruction_id: VisualizerInstructionId,
        report: VisualizerInstructionReport,
    ) {
        self.reports_per_instruction
            .lock()
            .entry(instruction_id)
            .and_modify(|v| v.push(report.clone()))
            .or_insert_with(|| vec1::vec1![report]);
    }

    pub fn with_draw_data(
        mut self,
        draw_data: impl IntoIterator<Item = re_renderer::QueueableDrawData>,
    ) -> Self {
        self.draw_data.extend(draw_data);
        self
    }

    /// Add a typed output payload for this visualizer.
    ///
    /// Each type can be stored at most once. Calling this multiple times with the same type
    /// overwrites the previous value.
    pub fn with_visualizer_data<T: std::any::Any + Send + Sync>(mut self, data: T) -> Self {
        self.visualizer_data
            .insert(TypeId::of::<T>(), Box::new(data));
        self
    }

    /// Retrieve a typed output payload previously stored with [`Self::with_visualizer_data`].
    pub fn get_visualizer_data<T: std::any::Any>(&self) -> Option<&T> {
        self.visualizer_data
            .get(&TypeId::of::<T>())
            .and_then(|b| b.downcast_ref::<T>())
    }
}

/// Element of a scene derived from a single archetype query.
///
/// Is populated after scene contexts and has access to them.
pub trait VisualizerSystem: Send + Sync + std::any::Any {
    // TODO(andreas): This should be able to list out the ContextSystems it needs.

    /// Information about which components are queried by the visualizer.
    ///
    /// Warning: this method is called on registration of the visualizer system in order
    /// to stear store subscribers. If subsequent calls to this method return different results,
    /// they may not be taken into account.
    fn visualizer_query_info(&self, app_options: &crate::AppOptions) -> VisualizerQueryInfo;

    /// View class that this visualizer prefers to be used in, eg: 2D or 3D.
    /// Useful for visualizers that can be displayed in 2D and 3D, so heuristics
    /// can determine the best view to use for the visualizer.
    fn affinity(&self) -> Option<ViewClassIdentifier> {
        None
    }

    /// Queries the chunk store and performs data conversions to make it ready for display.
    ///
    /// Mustn't query any data outside of the archetype.
    /// All output data should be placed in the returned [`VisualizerExecutionOutput`].
    fn execute(
        &self,
        ctx: &ViewContext<'_>,
        query: &ViewQuery<'_>,
        context_systems: &ViewContextCollection,
    ) -> Result<VisualizerExecutionOutput, ViewSystemExecutionError>;

    /// Optional custom UI shown in the selection panel for this visualizer instruction.
    ///
    /// Returns `true` if the custom UI replaces the default per-component value UI.
    /// Visualizers that need source-mapping selectors render them themselves as part of
    /// this UI. Returns `false` to fall back to the default per-component UI; the default
    /// impl renders nothing and returns `false`.
    fn selection_ui(
        &self,
        _ctx: &ViewContext<'_>,
        _ui: &mut egui::Ui,
        _data_result: &crate::DataResult,
        _instruction: &crate::VisualizerInstruction,
        _type_report: Option<&crate::VisualizerTypeReport>,
    ) -> bool {
        false
    }
}

pub struct VisualizerCollection {
    pub systems: BTreeMap<ViewSystemIdentifier, Box<dyn VisualizerSystem>>,
}

impl VisualizerCollection {
    #[inline]
    pub fn get_by_type_identifier(
        &self,
        name: ViewSystemIdentifier,
    ) -> Result<&dyn VisualizerSystem, ViewSystemExecutionError> {
        self.systems
            .get(&name)
            .map(|s| s.as_ref())
            .ok_or_else(|| ViewSystemExecutionError::VisualizerSystemNotFound(name.as_str()))
    }

    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = &dyn VisualizerSystem> {
        self.systems.values().map(|s| s.as_ref())
    }

    #[inline]
    pub fn iter_with_identifiers(
        &self,
    ) -> impl Iterator<Item = (ViewSystemIdentifier, &dyn VisualizerSystem)> {
        self.systems.iter().map(|s| (*s.0, s.1.as_ref()))
    }
}
