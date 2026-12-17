use crate::{Lens, LensBuilderError, op};
use arrow::array::{ArrayRef, StringArray};
use re_lenses_core::Selector;
use re_lenses_core::combinators::{Error, try_downcast};
use re_log_types::TimeType;
use re_sdk_types::archetypes::TextLog;

use super::FOXGLOVE_TIMESTAMP;

/// Creates a lens for converting [`foxglove.Log`] messages to Rerun's [`TextLog`] archetype.
///
/// [`foxglove.Log`]: https://docs.foxglove.dev/docs/sdk/schemas/log
pub fn log(time_type: TimeType) -> Result<Lens, LensBuilderError> {
    Lens::derive("foxglove.Log:message")
        .to_timeline(
            FOXGLOVE_TIMESTAMP,
            time_type,
            Selector::parse(".timestamp")?.pipe(op::timespec_to_nanos()),
        )
        .to_component(TextLog::descriptor_text(), Selector::parse(".message")?)
        .to_component(
            TextLog::descriptor_level(),
            Selector::parse(".level.name | foxglove::log_level()")?,
        )
        .build()
}

pub fn register_functions(
    registry: &mut re_lenses_core::function_registry::FunctionRegistry,
) -> Result<(), re_lenses_core::function_registry::FunctionRegistryError> {
    registry.register("log_level", foxglove_to_rerun_log_level)?;
    Ok(())
}

/// Returns a pipe-compatible function that maps Foxglove log level strings to Rerun
/// [`re_sdk_types::components::TextLogLevel`] strings.
fn foxglove_to_rerun_log_level() -> impl Fn(&ArrayRef) -> Result<Option<ArrayRef>, Error> {
    move |source: &ArrayRef| {
        let source = try_downcast::<StringArray>(source, "foxglove_to_rerun_log_level input")?;

        let result: StringArray = source
            .iter()
            .map(|level| match level {
                Some("WARNING") => Some("WARN"),
                Some("FATAL") => Some("CRITICAL"),
                // Rerun has no UNKNOWN level.
                Some("UNKNOWN") | None => None,
                // DEBUG, INFO, ERROR can be passed through as-is.
                other => other,
            })
            .collect();

        Ok(Some(std::sync::Arc::new(result) as ArrayRef))
    }
}
