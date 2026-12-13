use std::collections::BTreeMap;

use nohash_hasher::IntSet;

use re_chunk::{ComponentIdentifier, TimelineName};
use re_chunk_store::LatestAtQuery;
use re_entity_db::{EntityPath, TimeInt};
use re_sdk_types::blueprint::components::VisualizerInstructionId;
use re_sdk_types::blueprint::encodings::{
    ComponentMappingSource, ComponentSourceKind, VisualizerComponentMapping,
};
use re_sdk_types::{
    InvalidComponentIdentifierError,
    blueprint::archetypes::{self as blueprint_archetypes, EntityBehavior},
};

use crate::blueprint_helpers::BlueprintContext as _;
use crate::{
    ColumnName, DataResultTree, QueryRange, ViewHighlights, ViewId, ViewSystemIdentifier,
    ViewerContext,
};

/// Where the values of a visualizer component come from.
///
/// Mirrors [`VisualizerComponentMapping`], without the target.
#[derive(Clone, Debug, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub enum VisualizerComponentSource {
    /// See [`ComponentSourceKind::SourceComponent`] and [`ComponentSourceKind::Column`].
    ///
    /// Several sources are combined into one value per row.
    Sources(vec1::Vec1<MappingSource>),

    /// See [`ComponentSourceKind::Override`].
    Override,

    /// See [`ComponentSourceKind::Default`].
    Default,

    /// See [`ComponentSourceKind::AnnotationContext`].
    AnnotationContext,
}

/// One source of values that a [`VisualizerComponentSource::Sources`] reads.
///
/// Mirrors a [`ComponentMappingSource`] of kind [`ComponentSourceKind::SourceComponent`] or
/// [`ComponentSourceKind::Column`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub enum MappingSource {
    /// See [`ComponentSourceKind::SourceComponent`].
    Component(SourceComponent),

    /// See [`ComponentSourceKind::Column`].
    Column(SourceColumn),
}

/// A component of the entity that a [`MappingSource::Component`] reads.
#[derive(Clone, Debug, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub struct SourceComponent {
    pub component: ComponentIdentifier,

    /// Selector applied to `component`, empty for none.
    pub selector: String,
}

/// A column of the table of the view that a [`MappingSource::Column`] reads.
#[derive(Clone, Debug, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub struct SourceColumn {
    pub column: ColumnName,

    /// Selector applied to `column`, empty for none.
    pub selector: String,
}

impl SourceComponent {
    /// Reads `component` of the entity without a selector.
    pub fn simple_map(component: ComponentIdentifier) -> Self {
        Self {
            component,
            selector: String::new(),
        }
    }

    /// Returns a human-readable description of the source component.
    pub fn summary(&self) -> String {
        source_summary(self.component.as_str(), &self.selector)
    }
}

impl SourceColumn {
    /// Returns a human-readable description of the column.
    pub fn summary(&self) -> String {
        format!(
            "Column {}",
            source_summary(self.column.as_str(), &self.selector)
        )
    }
}

impl MappingSource {
    /// The source component, if this reads a component of the entity.
    pub fn as_component(&self) -> Option<&SourceComponent> {
        match self {
            Self::Component(source) => Some(source),
            Self::Column(_) => None,
        }
    }

    /// The column, if this reads a column of the table of the view.
    pub fn as_column(&self) -> Option<&SourceColumn> {
        match self {
            Self::Column(source) => Some(source),
            Self::Component(_) => None,
        }
    }

    /// Converts a [`ComponentMappingSource`] of a mapping for `target`.
    ///
    /// Sources of other kinds are an error, because they must be the only source.
    fn from_blueprint(
        target: &str,
        source: &ComponentMappingSource,
    ) -> Result<Self, InvalidComponentMappingError> {
        let ComponentMappingSource {
            kind,
            source,
            selector,
        } = source;
        let selector = selector.as_ref().map_or(String::new(), |s| s.to_string());

        match kind {
            ComponentSourceKind::SourceComponent => Ok(Self::Component(SourceComponent {
                component: ComponentIdentifier::try_new(
                    source.as_ref().map_or(target, |s| s.as_str()),
                )?,
                selector,
            })),

            ComponentSourceKind::Column => Ok(Self::Column(SourceColumn {
                column: source
                    .as_ref()
                    .map(|column| column.as_str())
                    .filter(|column| !column.is_empty())
                    .map(ColumnName::from)
                    .ok_or(InvalidComponentMappingError::MissingColumn)?,
                selector,
            })),

            ComponentSourceKind::Override
            | ComponentSourceKind::Default
            | ComponentSourceKind::AnnotationContext => {
                Err(InvalidComponentMappingError::SourceMustBeOnly {
                    target: target.to_owned(),
                    kind: *kind,
                })
            }
        }
    }

    /// Returns the [`ComponentMappingSource`] of this source.
    ///
    /// [`Self::from_blueprint`] reads it back.
    fn to_blueprint(&self) -> ComponentMappingSource {
        let (kind, source, selector) = match self {
            Self::Component(SourceComponent {
                component,
                selector,
            }) => (
                ComponentSourceKind::SourceComponent,
                component.as_str(),
                selector,
            ),
            Self::Column(SourceColumn { column, selector }) => {
                (ComponentSourceKind::Column, column.as_str(), selector)
            }
        };
        ComponentMappingSource::new(
            kind,
            Some(source),
            (!selector.is_empty()).then(|| selector.clone()),
        )
    }

    /// Returns a human-readable description of the source.
    pub fn summary(&self) -> String {
        match self {
            Self::Component(source) => source.summary(),
            Self::Column(source) => source.summary(),
        }
    }
}

impl From<SourceComponent> for MappingSource {
    fn from(source: SourceComponent) -> Self {
        Self::Component(source)
    }
}

impl From<SourceColumn> for MappingSource {
    fn from(source: SourceColumn) -> Self {
        Self::Column(source)
    }
}

impl From<SourceComponent> for VisualizerComponentSource {
    fn from(source: SourceComponent) -> Self {
        Self::Sources(vec1::vec1![source.into()])
    }
}

impl From<SourceColumn> for VisualizerComponentSource {
    fn from(source: SourceColumn) -> Self {
        Self::Sources(vec1::vec1![source.into()])
    }
}

/// Why a [`VisualizerComponentMapping`] can't be read.
#[derive(Debug, thiserror::Error)]
pub enum InvalidComponentMappingError {
    #[error(transparent)]
    InvalidComponentIdentifier(#[from] InvalidComponentIdentifierError),

    #[error("The component mapping for {target:?} has no sources")]
    NoSources { target: String },

    #[error(
        "The component mapping for {target:?} has a source of kind {kind}, which must be the only source"
    )]
    SourceMustBeOnly {
        target: String,
        kind: ComponentSourceKind,
    },

    #[error("A column source needs the name of the column")]
    MissingColumn,
}

impl VisualizerComponentSource {
    /// The number of sources, one for kinds other than [`Self::Sources`].
    pub fn source_count(&self) -> usize {
        match self {
            Self::Sources(sources) => sources.len(),
            Self::Override | Self::Default | Self::AnnotationContext => 1,
        }
    }

    /// The single source, if this reads exactly one component or column.
    pub fn single_source(&self) -> Option<&MappingSource> {
        match self {
            Self::Sources(sources) => match sources.as_slice() {
                [source] => Some(source),
                _ => None,
            },
            Self::Override | Self::Default | Self::AnnotationContext => None,
        }
    }

    /// The single source component, if this reads exactly one.
    pub fn single_source_component(&self) -> Option<&SourceComponent> {
        self.single_source()?.as_component()
    }

    /// Convert a [`VisualizerComponentMapping`] into a `VisualizerComponentSource`.
    ///
    /// Only a list of [`ComponentSourceKind::SourceComponent`] and [`ComponentSourceKind::Column`]
    /// sources may have more than one entry.
    pub fn from_blueprint_mapping(
        mapping: &VisualizerComponentMapping,
    ) -> Result<Self, InvalidComponentMappingError> {
        let VisualizerComponentMapping { target, sources } = mapping;
        let target = target.as_str();

        if let [source] = sources.as_slice() {
            match source.kind {
                ComponentSourceKind::SourceComponent | ComponentSourceKind::Column => {}
                ComponentSourceKind::Override => return Ok(Self::Override),
                ComponentSourceKind::Default => return Ok(Self::Default),
                ComponentSourceKind::AnnotationContext => return Ok(Self::AnnotationContext),
            }
        }

        let sources = sources
            .iter()
            .map(|source| MappingSource::from_blueprint(target, source))
            .collect::<Result<Vec<_>, _>>()?;

        let sources = vec1::Vec1::try_from_vec(sources).map_err(|_err| {
            InvalidComponentMappingError::NoSources {
                target: target.to_owned(),
            }
        })?;
        Ok(Self::Sources(sources))
    }

    /// Returns the component map entry of this source for `target`.
    ///
    /// [`Self::from_blueprint_mapping`] reads it back.
    fn to_blueprint_mapping(&self, target: ComponentIdentifier) -> VisualizerComponentMapping {
        let target = target.as_str();
        match self {
            Self::Sources(sources) => VisualizerComponentMapping::new_sources(
                target,
                sources.iter().map(MappingSource::to_blueprint),
            ),
            Self::Override => VisualizerComponentMapping::new_override(target),
            Self::Default => VisualizerComponentMapping::new_default(target),
            Self::AnnotationContext => VisualizerComponentMapping::new_annotation_context(target),
        }
    }

    /// Maps directly from the given source component without a selector.
    pub fn simple_map(source_component: ComponentIdentifier) -> Self {
        SourceComponent::simple_map(source_component).into()
    }

    /// The identity mapping for the given target component.
    pub fn identity(target: ComponentIdentifier) -> Self {
        Self::simple_map(target)
    }

    /// True if the mapping have no effect on the target.
    ///
    /// I.e. it maps directly from the target back to the target.
    pub fn is_identity_mapping(&self, target: ComponentIdentifier) -> bool {
        self == &Self::identity(target)
    }

    /// Returns a human-readable description of the source.
    pub fn summary(&self) -> String {
        match self {
            Self::Sources(sources) => sources
                .iter()
                .map(MappingSource::summary)
                .collect::<Vec<_>>()
                .join(", "),
            Self::AnnotationContext => "Annotation context".to_owned(),
            Self::Override => "Custom".to_owned(),
            Self::Default => "View default".to_owned(),
        }
    }
}

fn source_summary(source: &str, selector: &str) -> String {
    if selector.is_empty() {
        source.to_owned()
    } else if selector.starts_with('.') {
        format!("{source}{selector}")
    } else {
        format!("{source} {selector}")
    }
}

/// Component mappings for a visualizer instruction.
///
/// Maps from target component to source component (selector).
pub type VisualizerComponentMappings = BTreeMap<ComponentIdentifier, VisualizerComponentSource>;

/// A set of mandatory component mappings that form a single recommendation.
///
/// The invariant is that the identity mapping is always a valid state (i.e. `Default` produces
/// an empty/identity mapping that any visualizer satisfies).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub struct RecommendedMappings {
    mandatory_mappings: VisualizerComponentMappings,
}

impl RecommendedMappings {
    /// Creates a recommendation with a single mandatory mapping.
    pub fn new(target: ComponentIdentifier, source: VisualizerComponentSource) -> Self {
        Self {
            mandatory_mappings: BTreeMap::from([(target, source)]),
        }
    }

    /// Creates a recommendation from a set of mandatory mappings.
    pub fn from_mappings(mandatory_mappings: VisualizerComponentMappings) -> Self {
        Self { mandatory_mappings }
    }

    /// Returns `true` if all mandatory mappings in this recommendation are already
    /// satisfied by the given existing component mappings.
    pub fn is_covered_by(&self, existing_mappings: &VisualizerComponentMappings) -> bool {
        self.mandatory_mappings
            .iter()
            .all(|(component, recommended_source)| {
                let current_source = existing_mappings.get(component);
                let recommendation_is_identity = recommended_source.is_identity_mapping(*component);
                let current_mapping_is_identity =
                    current_source.is_none_or(|m| m.is_identity_mapping(*component));

                // Two mappings are considered equivalent when both are identity mappings for the
                // same target, or when they are exactly equal.
                (recommendation_is_identity && current_mapping_is_identity)
                    || current_source == Some(recommended_source)
            })
    }

    /// Returns a [`VisualizerInstruction`] with the recommended mappings.
    pub fn into_visualizer_instruction(
        self,
        id: VisualizerInstructionId,
        visualizer_type: ViewSystemIdentifier,
        override_base_path: &EntityPath,
    ) -> VisualizerInstruction {
        VisualizerInstruction::new(
            id,
            visualizer_type,
            override_base_path,
            self.mandatory_mappings,
        )
    }

    /// True if there is a mapping targeting the given component.
    pub fn contains_mapping_for_component(&self, component: &ComponentIdentifier) -> bool {
        self.mandatory_mappings.contains_key(component)
    }

    /// Returns the underlying component mappings.
    pub fn into_mappings(self) -> VisualizerComponentMappings {
        self.mandatory_mappings
    }

    /// Returns the underlying component mappings.
    pub fn mappings(&self) -> &VisualizerComponentMappings {
        &self.mandatory_mappings
    }

    /// Human-readable display name derived from the first component source.
    pub fn display_name(&self) -> Option<String> {
        self.mandatory_mappings
            .iter()
            .find_map(|(_target, source)| match source.single_source()? {
                MappingSource::Component(SourceComponent {
                    component,
                    selector,
                }) => {
                    let name = component.as_str();
                    let short_name = name
                        .strip_prefix("rerun.components.")
                        .or_else(|| name.strip_prefix("rerun."))
                        .unwrap_or(name);
                    Some(format!("{short_name}{selector}"))
                }
                MappingSource::Column(SourceColumn { column, selector }) => {
                    Some(format!("{column}{selector}"))
                }
            })
    }

    /// Returns the source for the given component mapping.
    pub fn get_source_for_component(
        &self,
        target: &ComponentIdentifier,
    ) -> Option<&VisualizerComponentSource> {
        self.mandatory_mappings.get(target)
    }
}

#[derive(Clone, Debug)]
pub struct VisualizerInstruction {
    pub id: VisualizerInstructionId,

    pub visualizer_type: ViewSystemIdentifier,

    /// The blueprint path to the override values for this visualizer instruction.
    pub override_path: EntityPath,

    /// List of components that have overrides for this visualizer instruction.
    ///
    /// Note that this does *not* take into account tree propagation of any special components
    /// like `Visible`, `Interactive` or transform components.
    pub component_overrides: IntSet<ComponentIdentifier>,

    /// Component mappings from target to source (selector).
    ///
    /// Keys are target components, values describe where to source components (selectors).
    /// Any target component not present here uses an auto-mapping strategy.
    pub component_mappings: VisualizerComponentMappings,
}

impl VisualizerInstruction {
    pub fn new(
        id: VisualizerInstructionId,
        visualizer_type: ViewSystemIdentifier,
        override_base_path: &EntityPath,
        component_mappings: VisualizerComponentMappings,
    ) -> Self {
        Self {
            override_path: Self::override_path_for(override_base_path, &id),
            id,
            visualizer_type,
            component_overrides: IntSet::default(),
            component_mappings,
        }
    }

    /// Returns the explicitly mapped source component, or the target for other sources or no
    /// mapping.
    ///
    /// Selectors are not included in the returned identifier.
    pub fn source_component(&self, target: ComponentIdentifier) -> ComponentIdentifier {
        self.component_mappings
            .get(&target)
            .and_then(VisualizerComponentSource::single_source_component)
            .map_or(target, |source| source.component)
    }

    pub fn override_path_for(
        override_base_path: &EntityPath,
        id: &VisualizerInstructionId,
    ) -> EntityPath {
        override_base_path.join(&EntityPath::from_single_string(id.to_string()))
    }

    /// The component mappings to write to the blueprint.
    pub fn blueprint_component_map(&self) -> Vec<VisualizerComponentMapping> {
        self.component_mappings
            .iter()
            .map(|(target, source)| source.to_blueprint_mapping(*target))
            .collect()
    }

    /// Writes component mappings and visualizer type to the blueprint store.
    pub fn write_instruction_to_blueprint(&self, ctx: &ViewerContext<'_>) {
        let new_visualizer_instruction =
            re_sdk_types::blueprint::archetypes::VisualizerInstruction::new(
                self.visualizer_type.as_str(),
            )
            // We always have to write the component map because it we may need to clear out old mappings.
            // TODO(andreas): can we avoid writing out needless data here? Often there are no mappings, so we keep writing empty arrays.
            .with_component_map(self.blueprint_component_map());

        ctx.save_blueprint_archetype(self.override_path.clone(), &new_visualizer_instruction);
    }

    /// Saves an override for the given component and value, and updates the blueprint instruction if necessary.
    pub fn save_override(
        &self,
        ctx: &ViewerContext<'_>,
        descriptor: &re_sdk_types::ComponentDescriptor,
        new_value: &dyn re_sdk_types::ComponentBatch,
    ) {
        let override_source = VisualizerComponentSource::Override;
        if self.component_mappings.get(&descriptor.component) != Some(&override_source) {
            let mut new_instruction = self.clone();
            new_instruction
                .component_mappings
                .insert(descriptor.component, override_source);
            new_instruction.write_instruction_to_blueprint(ctx);
        }

        ctx.save_blueprint_component(self.override_path.clone(), descriptor, new_value);
    }
}

/// This is the primary mechanism through which data is passed to a `View`.
///
/// It contains everything necessary to properly use this data in the context of the
/// `ViewSystem`s that it is a part of.
#[derive(Clone, Debug)]
pub struct DataResult {
    /// Where to retrieve the data from.
    pub entity_path: EntityPath,

    /// There are any visualizers that *can* run on this data result.
    pub any_visualizers_available: bool,

    /// Describes which visualizers should run for this data result.
    ///
    /// Invisible data results may still have visualizer instructions here,
    /// but they aren't considered active.
    ///
    /// [`Self::any_visualizers_available`] may be true even if this is empty.
    pub visualizer_instructions: Vec<VisualizerInstruction>,

    /// If true, this path is not actually included in the query results and is just here
    /// because of a common prefix.
    ///
    /// If this is true, `visualizers` must be empty.
    pub tree_prefix_only: bool,

    /// Whether the entity is visible.
    ///
    /// This is propagated through the entity tree.
    pub visible: bool,

    /// Whether the entity is interactive.
    ///
    /// This is propagated through the entity tree.
    pub interactive: bool,

    /// `EntityPath` in the Blueprint store where updated overrides should be written back
    /// for properties that apply to the individual entity only.
    pub override_base_path: EntityPath,

    /// What range is queried on the chunk store.
    ///
    /// This is sourced either from an override or via the `View`'s query range.
    pub query_range: QueryRange,
}

impl DataResult {
    /// The override path for this data result.
    ///
    /// This is **not** the override path for a concrete visualizer instruction yet.
    /// Refer to [`VisualizerInstruction::override_path`] for that.
    ///
    /// There are certain special "overrides" that are global to the entire entity (in the context of a view).
    /// Some of them are:
    /// - `EntityBehavior` (visible, interactive)
    /// - `CoordinateFrame`
    /// - `VisibleTimeRanges`
    ///
    /// All other overrides, are specific to a visualizer instruction and should use [`VisualizerInstruction::override_path`].
    #[inline]
    pub fn override_base_path(&self) -> &EntityPath {
        &self.override_base_path
    }

    /// Overrides the `visible` behavior such that the given value becomes set next frame.
    ///
    /// If no override is set, this will always set the override.
    /// If an override is set, this will either write an override or clear it if the parent has the desired value already.
    ///
    /// In either case, this will be effective only by the next frame.
    pub fn save_visible(
        &self,
        ctx: &ViewerContext<'_>,
        data_result_tree: &DataResultTree,
        new_value: bool,
    ) {
        // Check if we should instead clear an existing override.
        if self.has_base_override(ctx, EntityBehavior::descriptor_visible().component) {
            let parent_visibility = self
                .entity_path
                .parent()
                .and_then(|parent_path| data_result_tree.lookup_result_by_path(parent_path.hash()))
                .is_none_or(|data_result| data_result.is_visible());

            if parent_visibility == new_value {
                ctx.clear_blueprint_component(
                    self.override_base_path.clone(),
                    EntityBehavior::descriptor_visible(),
                );
                return;
            }
        }

        ctx.save_blueprint_archetype(
            self.override_base_path.clone(),
            &blueprint_archetypes::EntityBehavior::update_fields().with_visible(new_value),
        );
    }

    /// Overrides the `interactive` behavior such that the given value becomes set next frame.
    ///
    /// If no override is set, this will always set the override.
    /// If an override is set, this will either write an override or clear it if the parent has the desired value already.
    ///
    /// In either case, this will be effective only by the next frame.
    pub fn save_interactive(
        &self,
        ctx: &ViewerContext<'_>,
        data_result_tree: &DataResultTree,
        new_value: bool,
    ) {
        // Check if we should instead clear an existing override.
        if self.has_base_override(ctx, EntityBehavior::descriptor_interactive().component) {
            let parent_interactivity = self
                .entity_path
                .parent()
                .and_then(|parent_path| data_result_tree.lookup_result_by_path(parent_path.hash()))
                .is_none_or(|data_result| data_result.is_interactive());

            if parent_interactivity == new_value {
                ctx.clear_blueprint_component(
                    self.override_base_path.clone(),
                    EntityBehavior::descriptor_interactive(),
                );
                return;
            }
        }

        ctx.save_blueprint_archetype(
            self.override_base_path.clone(),
            &blueprint_archetypes::EntityBehavior::update_fields().with_interactive(new_value),
        );
    }

    fn has_base_override(&self, ctx: &ViewerContext<'_>, component: ComponentIdentifier) -> bool {
        ctx.store_context
            .blueprint
            .latest_at(ctx.blueprint_query, &self.override_base_path, [component])
            .get_if_loaded(component)
            .is_some()
    }

    /// Shorthand for checking for visibility on data overrides.
    ///
    /// Note that this won't check if the datastore store has visibility logged.
    // TODO(#6541): Check the datastore.
    #[inline]
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Shorthand for checking for interactivity on data overrides.
    ///
    /// Note that this won't check if the datastore store has interactivity logged.
    // TODO(#6541): Check the datastore.
    #[inline]
    pub fn is_interactive(&self) -> bool {
        self.interactive
    }

    /// Returns the query range for this data result.
    ///
    /// This is where "visible time range" is appled, if at all.
    pub fn query_range(&self) -> &QueryRange {
        &self.query_range
    }
}

pub type VisualizerInstructionsPerType<'a> =
    BTreeMap<ViewSystemIdentifier, Vec<(&'a DataResult, &'a VisualizerInstruction)>>;

#[derive(Debug)]
pub struct ViewQuery<'s> {
    /// The id of the space in which context the query happens.
    pub view_id: ViewId,

    /// The root of the space in which context the query happens.
    pub space_origin: &'s EntityPath,

    /// All active visualizer instructions for each visualizer type.
    ///
    /// These are only from visible data results.
    pub active_visualizer_instructions_per_type: VisualizerInstructionsPerType<'s>,

    /// The timeline we're on.
    pub timeline: TimelineName,

    /// The time on the timeline we're currently at.
    pub latest_at: TimeInt,

    /// Hover/select highlighting information for this view.
    ///
    /// TODO(andreas): This should be the result of a [`crate::ViewContextSystem`] instead?
    pub highlights: ViewHighlights,
}

impl<'s> ViewQuery<'s> {
    /// Iter over all visible data results and their visualizer instructions for the given visualizer type.
    pub fn iter_visualizer_instruction_for(
        &self,
        visualizer: ViewSystemIdentifier,
    ) -> impl Iterator<Item = (&'s DataResult, &'s VisualizerInstruction)> {
        self.active_visualizer_instructions_per_type
            .get(&visualizer)
            .into_iter()
            .flatten()
            .copied()
    }

    #[inline]
    pub fn latest_at_query(&self) -> LatestAtQuery {
        LatestAtQuery::new(self.timeline, self.latest_at)
    }
}

#[cfg(test)]
mod tests {
    use re_sdk_types::blueprint::encodings::{
        ComponentMappingSource, ComponentSourceKind, VisualizerComponentMapping,
    };

    use super::{
        InvalidComponentMappingError, SourceColumn, SourceComponent, VisualizerComponentSource,
    };

    /// Reads `column` of the table without a selector.
    fn column(column: &str) -> SourceColumn {
        SourceColumn {
            column: column.into(),
            selector: String::new(),
        }
    }

    /// Every kind of source gives one component map entry, and reading it gives the same source.
    /// Several sources keep their order, kinds and selectors.
    #[test]
    fn sources_round_trip_through_blueprint_mappings() {
        let target = "target".into();
        for source in [
            VisualizerComponentSource::simple_map("s".into()),
            column("c").into(),
            VisualizerComponentSource::Override,
            VisualizerComponentSource::Default,
            VisualizerComponentSource::AnnotationContext,
            VisualizerComponentSource::Sources(vec1::vec1![
                column("x").into(),
                SourceComponent {
                    component: "point".into(),
                    selector: ".y".to_owned(),
                }
                .into(),
            ]),
        ] {
            let mapping = source.to_blueprint_mapping(target);
            assert_eq!(
                VisualizerComponentSource::from_blueprint_mapping(&mapping).unwrap(),
                source,
                "{mapping:?}"
            );
        }
    }

    /// A mapping without sources can't be read.
    /// The error refers to the target of the mapping.
    #[test]
    fn mapping_without_sources_is_invalid() {
        let target = "Points2D:positions";
        let mapping =
            VisualizerComponentMapping::new_sources(target, Vec::<ComponentMappingSource>::new());

        let err = VisualizerComponentSource::from_blueprint_mapping(&mapping).unwrap_err();
        assert!(
            matches!(&err, InvalidComponentMappingError::NoSources { target: err_target } if err_target == target),
            "unexpected error: {err:?}"
        );
        assert!(err.to_string().contains(target));
    }

    /// A mapping that lists a source component together with a source of another kind can't be read.
    #[test]
    fn mixed_source_kinds_are_invalid() {
        let mapping = VisualizerComponentMapping::new_sources(
            "target",
            [
                ComponentMappingSource::source_component("x"),
                ComponentMappingSource::of_kind(ComponentSourceKind::Default),
            ],
        );

        let err = VisualizerComponentSource::from_blueprint_mapping(&mapping).unwrap_err();
        assert!(
            matches!(
                &err,
                InvalidComponentMappingError::SourceMustBeOnly {
                    kind: ComponentSourceKind::Default,
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );
    }

    /// A column source without a column name can't be read.
    #[test]
    fn column_source_without_name_is_invalid() {
        let mapping = VisualizerComponentMapping::new_sources(
            "Points2D:positions",
            [ComponentMappingSource::of_kind(ComponentSourceKind::Column)],
        );

        assert!(matches!(
            VisualizerComponentSource::from_blueprint_mapping(&mapping),
            Err(InvalidComponentMappingError::MissingColumn)
        ));
    }
}
