//! Various strongly typed sets of entities to express intent and avoid mistakes.

use ahash::HashMap;
use nohash_hasher::{IntMap, IntSet};
use re_chunk::ComponentIdentifier;
use re_lenses_core::Selector;
use re_log_types::EntityPath;
use re_sdk_types::blueprint::components::VisualizerInstructionId;
use re_types_core::ViewClassIdentifier;

use crate::{RecommendedMappings, ViewSystemIdentifier};

/// Ways a component can satisfy a visualizer input.
///
/// Disregarding heuristic mappings (which can have more complex transformations),
/// two components can be related on three different levels:
/// * the *semantic* component type (e.g. `rerun.components.Position3D`),
/// * the *encoding*, i.e. the Rerun datatype the component is built from (e.g. `rerun.encodings.Vec3D`),
/// * the *physical* Arrow datatype (e.g. `FixedSizeList(3 x non-null Float32)`).
///
/// Only the semantic type and the Arrow datatype are known at runtime — the encoding isn't tracked
/// by the store — but components that share an encoding always share their Arrow datatype.
#[derive(Clone, Debug, re_byte_size::SizeBytes)]
pub enum ComponentMatch {
    /// Registered transformations that produce the required component from this source.
    HeuristicMapping {
        /// The semantic component type if any.
        ///
        /// Note that `Some` doesn't necessarily mean that this is a Rerun type, it may still be a user supplied type.
        component_type: Option<re_chunk::ComponentType>,

        mappings: RecommendedMappings,
    },

    /// Only the physical datatype was matched, but semantics aren't the native ones.
    PhysicalDatatypeOnly {
        arrow_data_type: arrow::datatypes::DataType,

        /// The semantic component type if any.
        ///
        /// Note that `Some` doesn't necessarily mean that this is a Rerun type, it may still be a user supplied type.
        component_type: Option<re_chunk::ComponentType>,

        /// If this match was found via nested field access, contains the selectors to extract those fields
        /// along with their respective Arrow datatypes for ranking purposes.
        /// Empty for direct matches.
        field_accessors: Vec<(Selector, arrow::datatypes::DataType)>,
    },

    /// The Rerun native datatype was matched.
    ///
    /// For example the native type for a Rerun point cloud is `rerun.components.Position3D`.
    /// This is *not* concerned with the column name of the data, only the datatype.
    NativeSemantics {
        arrow_data_type: arrow::datatypes::DataType,

        /// The semantic component type if any.
        ///
        /// Note that `Some` doesn't necessarily mean that this is a Rerun type, it may still be a user supplied type.
        component_type: Option<re_chunk::ComponentType>,
    },
}

impl ComponentMatch {
    /// The source's semantic component type, if known.
    pub fn component_type(&self) -> Option<&re_chunk::ComponentType> {
        match self {
            Self::PhysicalDatatypeOnly { component_type, .. }
            | Self::NativeSemantics { component_type, .. }
            | Self::HeuristicMapping { component_type, .. } => component_type.as_ref(),
        }
    }
}

/// [`crate::VisualizabilityConstraints::SingleRequiredComponent`] matched for this entity with the given components.
#[derive(Clone, Debug, re_byte_size::SizeBytes)]
pub struct SingleRequiredComponentMatch {
    /// The component that needs to be mapped to one of the matches.
    pub target_component: ComponentIdentifier,

    /// Matches that the target component should map to.
    ///
    /// Guaranteed to have at least one entry.
    pub matches: IntMap<ComponentIdentifier, ComponentMatch>,
}

/// [`crate::VisualizabilityConstraints::BufferAndFormat`] matched for this entity.
///
/// Both a buffer component (matched by arrow datatype) and a format component
/// (matched by arrow datatype AND semantic type) were found on the entity,
/// or one source supplies both through a heuristic mapping.
#[derive(Clone, Debug, re_byte_size::SizeBytes)]
pub struct BufferAndFormatMatch {
    /// The buffer slot on the visualizer that needs to be mapped.
    pub buffer_target: ComponentIdentifier,

    /// The format slot on the visualizer that needs to be mapped.
    pub format_target: ComponentIdentifier,

    /// All entity components whose arrow datatype matched the buffer's expected type.
    /// Also includes sources that supply both inputs through a heuristic mapping.
    ///
    /// Guaranteed to have at least one entry.
    pub buffer_matches: IntMap<ComponentIdentifier, ComponentMatch>,

    /// The entity components that matched the format (by arrow datatype AND semantic type).
    ///
    /// Guaranteed to have at least one entry when the buffer and format are matched separately.
    /// Formats supplied by heuristic mappings are recorded in [`Self::buffer_matches`].
    pub format_matches: IntSet<ComponentIdentifier>,
}

impl BufferAndFormatMatch {
    /// Checks whether both inputs match by Arrow datatype and semantic type.
    fn has_native_buffer_and_format(&self) -> bool {
        !self.format_matches.is_empty()
            && self
                .buffer_matches
                .values()
                .any(|info| matches!(info, ComponentMatch::NativeSemantics { .. }))
    }
}

/// Describes why a given entity was marked as visualizable.
#[derive(Clone, Debug, re_byte_size::SizeBytes)]
pub enum VisualizableReason {
    /// The entity is visualizable because all entities are visualizable for this type.
    Always,

    /// [`crate::VisualizabilityConstraints::AnyBuiltinComponent`] matched for this entity.
    ExactMatchAny,

    /// See [`SingleRequiredComponentMatch`].
    SingleRequiredComponentMatch(SingleRequiredComponentMatch),

    /// See [`BufferAndFormatMatch`].
    BufferAndFormatMatch(BufferAndFormatMatch),
}

impl VisualizableReason {
    /// Recommends native sources, then heuristics, otherwise identity mapping.
    pub fn recommended_mappings(&self) -> vec1::Vec1<RecommendedMappings> {
        let single_component_match = match self {
            Self::SingleRequiredComponentMatch(m) => m,
            Self::BufferAndFormatMatch(_) => {
                return vec1::Vec1::try_from_vec(self.heuristic_mappings().cloned().collect())
                    .unwrap_or_else(|_| vec1::vec1![RecommendedMappings::default()]);
            }
            Self::Always | Self::ExactMatchAny => {
                return vec1::vec1![RecommendedMappings::default()];
            }
        };
        if self.full_native_match(single_component_match.target_component) {
            return vec1::vec1![RecommendedMappings::default()];
        }

        let mut native_sources: Vec<_> = single_component_match
            .matches
            .iter()
            .filter_map(|(source, info)| {
                matches!(info, ComponentMatch::NativeSemantics { .. }).then_some(*source)
            })
            .collect();
        native_sources.sort();

        let native_mappings = native_sources
            .into_iter()
            .map(|source| {
                RecommendedMappings::new(
                    single_component_match.target_component,
                    crate::VisualizerComponentSource::simple_map(source),
                )
            })
            .collect();
        if let Ok(mappings) = vec1::Vec1::try_from_vec(native_mappings) {
            // If there's any native mappings, we recommend those and drop everything else.
            // (native mappings are extremely strong candidates and more complex heuristic look rather unreasonable next to them!)
            return mappings;
        }

        vec1::Vec1::try_from_vec(self.heuristic_mappings().cloned().collect())
            .unwrap_or_else(|_| vec1::vec1![RecommendedMappings::default()])
    }

    /// Heuristic recommendations in source order, omitted when a native source matches.
    /// For buffer-and-format visualizers, this requires both inputs to match by Arrow datatype
    /// and semantic type.
    pub fn heuristic_mappings(&self) -> impl Iterator<Item = &RecommendedMappings> {
        let mappings = match self {
            Self::SingleRequiredComponentMatch(m)
                if !m
                    .matches
                    .values()
                    .any(|info| matches!(info, ComponentMatch::NativeSemantics { .. })) =>
            {
                Some(&m.matches)
            }
            Self::BufferAndFormatMatch(m) if !m.has_native_buffer_and_format() => {
                Some(&m.buffer_matches)
            }
            _ => None,
        };
        mappings.into_iter().flat_map(|m| {
            let mut sources: Vec<_> = m
                .iter()
                .filter_map(|(source, match_info)| match match_info {
                    ComponentMatch::HeuristicMapping { mappings, .. } => Some((source, mappings)),
                    _ => None,
                })
                .collect();
            // Recommendation order must not depend on hash map iteration order.
            sources.sort_by_key(|(source, _)| **source);
            sources.into_iter().map(|(_, mappings)| mappings)
        })
    }

    /// Returns true if this match reason is a perfect match for the given component identifier.
    pub fn full_native_match(&self, component_identifier: ComponentIdentifier) -> bool {
        match self {
            Self::Always | Self::ExactMatchAny => true,

            Self::SingleRequiredComponentMatch(m) => m
                .matches
                .get(&component_identifier)
                .map(|info| matches!(info, ComponentMatch::NativeSemantics { .. }))
                .unwrap_or(false),

            Self::BufferAndFormatMatch(m) => {
                // Format is always native by construction (semantic match required).
                if m.format_matches.contains(&component_identifier) {
                    return true;
                }
                // Check if the buffer has a native semantic match.
                m.buffer_matches
                    .get(&component_identifier)
                    .map(|info| matches!(info, ComponentMatch::NativeSemantics { .. }))
                    .unwrap_or(false)
            }
        }
    }

    /// Returns true if this component is known to match only by its physical arrow datatype,
    /// i.e. its semantics are *not* the ones the visualizer natively works with.
    ///
    /// For example, `GaussianSplats3D:scales` (`Scale3D`) matches the `Points3D:positions`
    /// (`Position3D`) slot only physically, since both share the `rerun.encodings.Vec3D` encoding.
    ///
    /// Unlike the negation of [`Self::full_native_match`], components that aren't part of this
    /// match at all are *not* reported as physical-only.
    /// This makes it suitable for ranking mapping candidates that may map components
    /// beyond the ones this reason is concerned with.
    pub fn physical_datatype_only_match(&self, component_identifier: ComponentIdentifier) -> bool {
        match self {
            Self::Always | Self::ExactMatchAny => false,

            Self::SingleRequiredComponentMatch(m) => matches!(
                m.matches.get(&component_identifier),
                Some(ComponentMatch::PhysicalDatatypeOnly { .. })
            ),

            // Format matches are always native by construction (semantic match required).
            Self::BufferAndFormatMatch(m) => matches!(
                m.buffer_matches.get(&component_identifier),
                Some(ComponentMatch::PhysicalDatatypeOnly { .. })
            ),
        }
    }
}

/// List of entities that are visualizable with a given visualizer.
///
/// Note that this filter latches:
/// An entity is marked visualizable if it at any point in time on any timeline has all required components.
///
/// We evaluate this filtering step entirely by store subscriber and provide a reason
/// for why this entity was deemed visualizable. This in turn implies that this can
/// *not* be influenced by individual view setups.
#[derive(Default, Clone, Debug, re_byte_size::SizeBytes)]
pub struct VisualizableEntities(pub IntMap<EntityPath, VisualizableReason>);

impl std::ops::Deref for VisualizableEntities {
    type Target = IntMap<EntityPath, VisualizableReason>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Entities for which a visualizer is indicated to apply by default.
///
/// An entity is indicated if, at any point in time on any timeline, it has either:
/// * A component associated with the visualizer's relevant archetype.
/// * A source component with a registered heuristic mapping that produces the visualizer's
///   required input under [`crate::VisualizabilityConstraints::SingleRequiredComponent`].
///   No explicitly logged archetype indicator is required in this case.
///
/// If the visualizer has no relevant archetype, all entities in the store are indicated.
/// Indication latches and does not imply membership in [`VisualizableEntities`].
#[derive(Default, Clone, Debug, re_byte_size::SizeBytes)]
pub struct IndicatedEntities(pub IntSet<EntityPath>);

impl std::ops::Deref for IndicatedEntities {
    type Target = IntSet<EntityPath>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// List of elements per visualizer system.
///
/// Careful, if you're in the context of a view, this may contain visualizers that aren't relevant to the current view.
/// Refer to [`PerVisualizerTypeInViewClass`] for a collection that is limited to visualizers active for a given view.
#[derive(Debug, re_byte_size::SizeBytes)]
pub struct PerVisualizerType<T>(pub IntMap<ViewSystemIdentifier, T>);

impl<T> std::ops::Deref for PerVisualizerType<T> {
    type Target = IntMap<ViewSystemIdentifier, T>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T: Clone> Clone for PerVisualizerType<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

// Manual default impl, otherwise T: Default would be required.
impl<T> Default for PerVisualizerType<T> {
    fn default() -> Self {
        Self(IntMap::default())
    }
}

impl<T> PerVisualizerType<T> {
    /// Convert from `PerVisualizerType<T>` to `PerVisualizerType<&T>`.
    #[inline]
    pub fn as_ref(&self) -> PerVisualizerType<&T> {
        PerVisualizerType(self.0.iter().map(|(&k, v)| (k, v)).collect())
    }
}

/// Like [`PerVisualizerType`], but ensured that all visualizers are relevant for the given view class.
#[derive(Debug)]
pub struct PerVisualizerTypeInViewClass<T> {
    /// View for which this list is filtered down.
    ///
    /// Most of the time we don't actually need this field but it is useful for debugging
    /// and ensuring that [`Self::per_visualizer`] is scoped down to this view.
    pub view_class_identifier: ViewClassIdentifier,

    /// Items per visualizer system.
    pub per_visualizer: IntMap<ViewSystemIdentifier, T>,
}

impl<T> PerVisualizerTypeInViewClass<T> {
    pub fn empty(view_class_identifier: ViewClassIdentifier) -> Self {
        Self {
            view_class_identifier,
            per_visualizer: Default::default(),
        }
    }
}

impl<T> std::ops::Deref for PerVisualizerTypeInViewClass<T> {
    type Target = IntMap<ViewSystemIdentifier, T>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.per_visualizer
    }
}

/// List of elements per visualizer instruction id.
#[derive(Debug, re_byte_size::SizeBytes)]
pub struct PerVisualizerInstruction<T>(pub HashMap<VisualizerInstructionId, T>);

impl<T> std::ops::Deref for PerVisualizerInstruction<T> {
    type Target = HashMap<VisualizerInstructionId, T>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for PerVisualizerInstruction<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T: Clone> Clone for PerVisualizerInstruction<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

// Manual default impl, otherwise T: Default would be required.
impl<T> Default for PerVisualizerInstruction<T> {
    fn default() -> Self {
        Self(HashMap::default())
    }
}
