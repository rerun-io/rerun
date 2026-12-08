// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// General visualization behavior of an entity.
///
/// Its fields currently only have an effect when sent as part of a blueprint (e.g. as a view override), not when logged together with the data.
/// See <https://github.com/rerun-io/rerun/issues/6541>.
///
/// \example archetypes/entity_behavior missing="cpp,rs" image="https://static.rerun.io/entity_behavior/bb1023da6ddd06ff9dfd6420cce99e53646ebd12/1024w.png" alt="2D view with two nested box outlines and one diagonal line, while the point and the other line are hidden by entity behavior overrides"
#[rerun::rerun_type]
#[docs(category = "General")]
#[rerun(scope = "blueprint")]
#[rerun(state = "stable")]
pub struct EntityBehavior {
    /// Whether the entity can be interacted with.
    ///
    /// This property is propagated down the entity hierarchy until another child entity
    /// sets `interactive` to a different value at which point propagation continues with that value instead.
    ///
    /// Defaults to parent's `interactive` value or true if there is no parent.
    #[rerun(optional)]
    pub interactive: Option<rerun::components::Interactive>,

    /// Whether the entity is visible.
    ///
    /// This property is propagated down the entity hierarchy until another child entity
    /// sets `visible` to a different value at which point propagation continues with that value instead.
    ///
    /// Defaults to parent's `visible` value or true if there is no parent.
    #[rerun(optional)]
    pub visible: Option<rerun::components::Visible>,
}
