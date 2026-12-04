use re_types_core::encodings::Utf8;
use re_types_core::{ArrowString, ComponentIdentifier, InvalidComponentIdentifierError};

use crate::blueprint::encodings::{
    ComponentMappingSource, ComponentSourceKind, VisualizerComponentMapping,
};

impl ComponentMappingSource {
    /// Create a new source of the given kind.
    ///
    /// This is the most general constructor.
    /// For common cases, prefer the more specific constructors like
    /// [`Self::source_component`] or [`Self::of_kind`].
    pub fn new(
        kind: ComponentSourceKind,
        source: Option<impl Into<ArrowString>>,
        selector: Option<impl Into<ArrowString>>,
    ) -> Self {
        Self {
            kind,
            source: source.map(Into::into),
            selector: selector.map(Into::into),
        }
    }

    /// A source that reads a component of the entity.
    pub fn source_component(source_component: impl Into<ArrowString>) -> Self {
        Self::new(
            ComponentSourceKind::SourceComponent,
            Some(source_component),
            None::<ArrowString>,
        )
    }

    /// A source that reads a column of the table the view shows, by its physical name.
    pub fn column(column: impl Into<ArrowString>) -> Self {
        Self::new(
            ComponentSourceKind::Column,
            Some(column),
            None::<ArrowString>,
        )
    }

    /// A source of the given kind without a source name or selector.
    pub fn of_kind(kind: ComponentSourceKind) -> Self {
        Self::new(kind, None::<ArrowString>, None::<ArrowString>)
    }

    /// Applies `selector` to the values of this source.
    #[must_use]
    pub fn with_selector(mut self, selector: impl Into<ArrowString>) -> Self {
        self.selector = Some(selector.into());
        self
    }
}

impl VisualizerComponentMapping {
    /// The [`ComponentIdentifier`] this mapping targets.
    ///
    /// Fails if `target` is invalid (e.g. empty).
    pub fn target_component(&self) -> Result<ComponentIdentifier, InvalidComponentIdentifierError> {
        ComponentIdentifier::try_new(self.target.as_str())
    }

    /// Create a new visualizer component mapping with a single source.
    ///
    /// This is the most general constructor for a single source.
    /// For common cases, prefer the more specific constructors like
    /// [`Self::new_default`], [`Self::new_source_component`], or [`Self::new_override`].
    pub fn new(
        target: impl Into<Utf8>,
        source_kind: ComponentSourceKind,
        source_component: Option<impl Into<ArrowString>>,
        selector: Option<impl Into<ArrowString>>,
    ) -> Self {
        Self::new_sources(
            target,
            [ComponentMappingSource::new(
                source_kind,
                source_component,
                selector,
            )],
        )
    }

    /// Create a new visualizer component mapping from its sources.
    ///
    /// Several sources are combined into one value of the target, see [`Self::sources`].
    pub fn new_sources(
        target: impl Into<Utf8>,
        sources: impl IntoIterator<Item = ComponentMappingSource>,
    ) -> Self {
        Self {
            target: target.into(),
            sources: sources.into_iter().collect(),
        }
    }

    /// Creates a new mapping that points to the view's default for the given target.
    ///
    /// # Example
    /// ```ignore
    /// // Use the view's default color instead of the entity's color
    /// VisualizerComponentMapping::new_default("SeriesLines:colors")
    /// ```
    pub fn new_default(target: impl Into<Utf8>) -> Self {
        Self::new_sources(
            target,
            [ComponentMappingSource::of_kind(
                ComponentSourceKind::Default,
            )],
        )
    }

    /// Creates a new mapping that sources from a specific component.
    ///
    /// # Example
    /// ```ignore
    /// // Source scalars from a custom component instead of the default
    /// VisualizerComponentMapping::new_source_component(
    ///     "Scalars:scalars",
    ///     "plot:my_custom_scalar",
    /// )
    /// ```
    pub fn new_source_component(
        target: impl Into<Utf8>,
        source_component: impl Into<ArrowString>,
    ) -> Self {
        Self::new_sources(
            target,
            [ComponentMappingSource::source_component(source_component)],
        )
    }

    /// Creates a new mapping that sources from a specific component using a selector.
    ///
    /// Selectors use jq-like syntax to pick a specific field within a component.
    ///
    /// # Example
    /// ```ignore
    /// // Pick just the x component from a vector
    /// VisualizerComponentMapping::new_source_component_with_selector("Scalar:scalar", "position", ".x")
    /// ```
    pub fn new_source_component_with_selector(
        target: impl Into<Utf8>,
        source_component: impl Into<ArrowString>,
        selector: impl Into<ArrowString>,
    ) -> Self {
        Self::new_sources(
            target,
            [ComponentMappingSource::source_component(source_component).with_selector(selector)],
        )
    }

    /// Creates a new mapping that uses an override value for the given target.
    ///
    /// This is typically not needed since in presence of an override,
    /// the override value will be used automatically unless specified otherwise.
    pub fn new_override(target: impl Into<Utf8>) -> Self {
        Self::new_sources(
            target,
            [ComponentMappingSource::of_kind(
                ComponentSourceKind::Override,
            )],
        )
    }

    /// Creates a new mapping that resolves the given target from the annotation context.
    pub fn new_annotation_context(target: impl Into<Utf8>) -> Self {
        Self::new_sources(
            target,
            [ComponentMappingSource::of_kind(
                ComponentSourceKind::AnnotationContext,
            )],
        )
    }

    /// Creates a new mapping that reads a column of the table the view shows.
    ///
    /// # Example
    /// ```ignore
    /// // Take the radius of each point from the `size` column
    /// VisualizerComponentMapping::new_column("Points2D:radii", "size")
    /// ```
    pub fn new_column(target: impl Into<Utf8>, column: impl Into<ArrowString>) -> Self {
        Self::new_sources(target, [ComponentMappingSource::column(column)])
    }

    /// Creates a new mapping that combines several columns of the table the view shows.
    ///
    /// The target's datatype is a fixed size list with one element per column.
    ///
    /// # Example
    /// ```ignore
    /// // Take the x and y coordinates of each point from two columns
    /// VisualizerComponentMapping::new_columns("Points2D:positions", ["x", "y"])
    /// ```
    pub fn new_columns(
        target: impl Into<Utf8>,
        columns: impl IntoIterator<Item = impl Into<ArrowString>>,
    ) -> Self {
        Self::new_sources(
            target,
            columns.into_iter().map(ComponentMappingSource::column),
        )
    }
}
