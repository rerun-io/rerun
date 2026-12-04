use super::Clear;

impl Clear {
    /// Returns a non-recursive clear.
    ///
    /// This will empty all components of the associated entity at the logged timepoint.
    /// Children will be left untouched.
    #[inline]
    pub fn flat() -> Self {
        Self::new(false)
    }

    /// Returns a recursive clear.
    ///
    /// This will empty all components of the associated entity at the logged timepoint, as well as
    /// all components of all its recursive children.
    // TODO(RR-6225): remove
    #[deprecated(
        since = "0.45.0",
        note = "Recursive clears are deprecated. Log `Clear::flat()` on each entity instead."
    )]
    pub fn recursive() -> Self {
        Self::new(true)
    }
}
