#[expect(unused_imports, clippy::unused_trait_names)] // used in docstrings
use crate::Component;
use crate::{ComponentDescriptor, DeserializationResult};

// ---

/// An archetype is a high-level construct that represents a set of [`Component`]s that usually
/// play well with each other (i.e. they compose nicely).
///
/// Internally, it is no different than a collection of components, but working at that higher
/// layer of abstraction opens opportunities for nicer APIs & tools that wouldn't be possible
/// otherwise.
///
/// E.g. consider the `crate::archetypes::Points3D` archetype, which represents the set of
/// components to consider when working with a 3D point cloud within Rerun.
pub trait Archetype {
    /// The fully-qualified name of this archetype, e.g. `rerun.archetypes.Points2D`.
    fn name() -> ArchetypeName;

    /// Readable name for displaying in UI.
    fn display_name() -> &'static str;

    // ---

    /// Returns all component descriptors that _must_ be provided by the user when constructing this archetype.
    fn required_components() -> std::borrow::Cow<'static, [ComponentDescriptor]>;

    /// Returns all component descriptors that _should_ be provided by the user when constructing this archetype.
    #[inline]
    fn recommended_components() -> std::borrow::Cow<'static, [ComponentDescriptor]> {
        std::borrow::Cow::Owned(vec![])
    }

    /// Returns all component descriptors that _may_ be provided by the user when constructing this archetype.
    #[inline]
    fn optional_components() -> std::borrow::Cow<'static, [ComponentDescriptor]> {
        std::borrow::Cow::Borrowed(&[])
    }

    /// Returns all component descriptors that must, should and may be provided by the user when constructing
    /// this archetype.
    ///
    /// The default implementation always does the right thing, at the cost of some runtime
    /// allocations.
    /// If you know all your component descriptors statically, you can override this method to get rid of the
    /// extra allocations.
    #[inline]
    fn all_components() -> std::borrow::Cow<'static, [ComponentDescriptor]> {
        [
            Self::required_components().into_owned(),
            Self::recommended_components().into_owned(),
            Self::optional_components().into_owned(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .into()
    }

    /// Utility method based on [`Self::all_components`] to return all component identifiers.
    #[inline]
    fn all_component_identifiers() -> impl Iterator<Item = ComponentIdentifier> {
        match Self::all_components() {
            // Need to resolve the Cow to work around borrow checker not being able to take ownership of it otherwise.
            std::borrow::Cow::Borrowed(components) => {
                itertools::Either::Left(components.iter().map(|c| c.component))
            }

            std::borrow::Cow::Owned(components) => {
                itertools::Either::Right(components.into_iter().map(|c| c.component))
            }
        }
    }

    // ---

    /// Given an iterator of Arrow arrays and their respective field metadata, deserializes them
    /// into this archetype.
    ///
    /// Arrow arrays that are unknown to this [`Archetype`] will simply be ignored and a warning
    /// logged to stderr.
    #[inline]
    fn from_arrow(
        data: impl IntoIterator<Item = (arrow::datatypes::Field, ::arrow::array::ArrayRef)>,
    ) -> DeserializationResult<Self>
    where
        Self: Sized,
    {
        let components = data
            .into_iter()
            .map(|(field, array)| {
                let descr = ComponentDescriptor::try_from(field)
                    .map_err(|err| crate::DeserializationError::ValidationError(err.to_string()))?;
                Ok((descr, array))
            })
            .collect::<DeserializationResult<Vec<_>>>()?;
        Self::from_arrow_components(components)
    }

    /// Given an iterator of Arrow arrays and their respective [`ComponentDescriptor`]s, deserializes them
    /// into this archetype.
    ///
    /// Arrow arrays that are unknown to this [`Archetype`] will simply be ignored and a warning
    /// logged to stderr.
    #[inline]
    fn from_arrow_components(
        data: impl IntoIterator<Item = (ComponentDescriptor, ::arrow::array::ArrayRef)>,
    ) -> DeserializationResult<Self>
    where
        Self: Sized,
    {
        _ = data; // NOTE: do this here to avoid breaking users' autocomplete snippets
        Err(crate::DeserializationError::NotImplemented {
            fqname: Self::name().to_string(),
            backtrace: Box::new(std::backtrace::Backtrace::capture()),
        })
    }
}

/// Indicates that the archetype has reflection data available for it.
pub trait ArchetypeReflectionMarker {}

// ---

re_string_interner::declare_new_type_nonempty!(
    /// The fully-qualified name of an [`Archetype`], e.g. `rerun.archetypes.Points3D`.
    ///
    /// This name is used both as an identifier and as a display label: it is part of what
    /// identifies a column (see [`crate::ComponentDescriptor`]) and is used as a map key,
    /// and it is also shown in short form to the user, via [`ArchetypeName::short_name`].
    pub struct ArchetypeName;
);

impl ArchetypeName {
    /// Runs some asserts in debug mode to make sure the name is not weird.
    #[inline]
    #[track_caller]
    pub fn sanity_check(&self) {
        let full_name = self.0.as_str();
        re_log::debug_assert!(
            !full_name.starts_with("rerun.archetypes.rerun.archetypes."),
            "Found archetype with full name {full_name:?}. Maybe some bad round-tripping?"
        );
    }

    /// Returns the fully-qualified name, e.g. `rerun.archetypes.Points3D`.
    ///
    /// This is the default `Display` implementation for [`ArchetypeName`].
    #[inline]
    pub fn full_name(&self) -> &'static str {
        self.sanity_check();
        self.0.as_str()
    }

    /// Returns the unqualified name, e.g. `Points3D`.
    ///
    /// Used for most UI elements.
    ///
    /// ```
    /// # use re_types_core::ArchetypeName;
    /// assert_eq!(ArchetypeName::from("rerun.archetypes.Points3D").short_name(), "Points3D");
    /// ```
    #[inline]
    pub fn short_name(&self) -> &'static str {
        self.sanity_check();
        let full_name = self.0.as_str();
        if let Some(short_name) = full_name.strip_prefix("rerun.archetypes.") {
            short_name
        } else if let Some(short_name) = full_name.strip_prefix("rerun.blueprint.archetypes.") {
            short_name
        } else if let Some(short_name) = full_name.strip_prefix("rerun.") {
            short_name
        } else {
            full_name
        }
    }

    /// Url to the rerun docs for this Rerun archetype.
    pub fn doc_url(&self) -> Option<String> {
        // This code should be correct as long as this url passes our link checker:
        // https://rerun.com/docs/reference/types/archetypes/line_strips3d
        let short_name_pascal_case = self.full_name().strip_prefix("rerun.archetypes.")?;
        let archetype_name_snake_case = re_case::to_snake_case(short_name_pascal_case);
        let base_url = "https://rerun.com/docs/reference/types/archetypes";
        Some(format!("{base_url}/{archetype_name_snake_case}"))
    }
}

// ---

re_string_interner::declare_new_type_nonempty!(
    /// Uniquely identifies a component (a field of data) within an entity.
    ///
    /// It comes in one of two shapes:
    /// * **Archetype-qualified**: the archetype's [short name][`ArchetypeName::short_name`] and the
    ///   field name joined by a colon, e.g. `Points3D:positions`, `Scalars:scalars`, or
    ///   `user.CustomPoints:colors` for a custom archetype. This is the common case for data logged
    ///   through an archetype; construct it with [`ComponentIdentifier::from_archetype_field`].
    /// * **Bare field name**: just the field name, e.g. `positions`, used for data logged without an
    ///   archetype (see [`crate::DynamicArchetype`] and `AnyValues`).
    ///
    /// The empty string is not a valid identifier.
    pub struct ComponentIdentifier;
);

impl ComponentIdentifier {
    /// Construct from an archetype name and a field name, e.g. `Points3D:positions`.
    ///
    /// Uses the archetype's [short name][`ArchetypeName::short_name`].
    #[inline]
    pub fn from_archetype_field(archetype: ArchetypeName, field: &str) -> Self {
        // The result always contains a `:`, so it can never be empty:
        Self::try_new(format!("{}:{field}", archetype.short_name()))
            .expect("`archetype:field` is never empty")
    }
}
