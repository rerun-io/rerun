use std::sync::Arc;

use crate::{Lens, LensBuilderError};
use arrow::array::{Array as _, ArrayRef, StringArray, StructArray, UInt8Array, UInt32Array};
use re_lenses_core::Selector;
use re_lenses_core::combinators::{Error, try_downcast};
use re_sdk_types::ComponentDescriptor;
use re_sdk_types::archetypes::TextLog;
use re_sdk_types::encodings::Rgba32;

use crate::semantic::helpers::get_field_as;

const LOG_ARCHETYPE: &str = "rcl_interfaces.msg.Log";

/// Creates a lens for `rcl_interfaces/msg/Log` messages.
pub fn log() -> Result<Lens, LensBuilderError> {
    Lens::derive("rcl_interfaces.msg.Log:message")
        .to_component(
            TextLog::descriptor_text(),
            Selector::parse("ros2::log_text()")?,
        )
        .to_component(
            TextLog::descriptor_level(),
            Selector::parse(".level | ros2::log_level()")?,
        )
        .to_component(
            TextLog::descriptor_color(),
            Selector::parse(".level | ros2::log_color()")?,
        )
        // TODO(#11098): these should be part of the `TextLog` archetype instead.
        .to_component(
            ComponentDescriptor::partial("file").with_archetype(LOG_ARCHETYPE.into()),
            Selector::parse(".file")?,
        )
        .to_component(
            ComponentDescriptor::partial("function").with_archetype(LOG_ARCHETYPE.into()),
            Selector::parse(".function")?,
        )
        .to_component(
            ComponentDescriptor::partial("line").with_archetype(LOG_ARCHETYPE.into()),
            Selector::parse(".line")?,
        )
        .build()
}

pub fn register_functions(
    registry: &mut re_lenses_core::function_registry::FunctionRegistry,
) -> Result<(), re_lenses_core::function_registry::FunctionRegistryError> {
    registry.register("log_text", ros2_log_text)?;
    registry.register("log_level", ros2_log_level)?;
    registry.register("log_color", ros2_log_color)?;
    Ok(())
}

/// Formats the log text as `[{name}] {msg}`.
fn ros2_log_text() -> impl Fn(&ArrayRef) -> Result<Option<ArrayRef>, Error> + Send + Sync {
    move |source: &ArrayRef| {
        let struct_array = try_downcast::<StructArray>(source, "ros2::log_text input")?;

        let name_array = get_field_as::<StringArray>(struct_array, "name")?;
        let msg_array = get_field_as::<StringArray>(struct_array, "msg")?;

        let result: StringArray = (0..struct_array.len())
            .map(|i| {
                if struct_array.is_null(i) || msg_array.is_null(i) || name_array.is_null(i) {
                    None
                } else {
                    Some(format!("[{}] {}", name_array.value(i), msg_array.value(i)))
                }
            })
            .collect();

        Ok(Some(Arc::new(result) as ArrayRef))
    }
}

/// Maps ROS 2 numeric log levels to Rerun `TextLogLevel` strings.
fn ros2_log_level() -> impl Fn(&ArrayRef) -> Result<Option<ArrayRef>, Error> + Send + Sync {
    move |source: &ArrayRef| {
        let levels = try_downcast::<UInt8Array>(source, "ros2::log_level input")?;

        let result: StringArray = levels
            .iter()
            .map(|maybe_level| {
                maybe_level.map(|level| match level {
                    10 => "DEBUG",
                    20 => "INFO",
                    30 => "WARN",
                    40 => "ERROR",
                    50 => "CRITICAL",
                    _ => "UNKNOWN",
                })
            })
            .collect();

        Ok(Some(Arc::new(result) as ArrayRef))
    }
}

/// Maps ROS 2 numeric log levels to a packed RGBA `u32` color.
fn ros2_log_color() -> impl Fn(&ArrayRef) -> Result<Option<ArrayRef>, Error> + Send + Sync {
    move |source: &ArrayRef| {
        let levels = try_downcast::<UInt8Array>(source, "ros2::log_color input")?;

        let result: UInt32Array = levels
            .iter()
            .map(|maybe_level| {
                maybe_level.map(|level| match level {
                    20 => Rgba32::from_rgb(0, 128, 255).0,
                    30 => Rgba32::from_rgb(255, 165, 0).0,
                    40 => Rgba32::from_rgb(255, 0, 0).0,
                    50 => Rgba32::from_rgb(139, 0, 0).0,
                    _ => Rgba32::from_rgb(128, 128, 128).0,
                })
            })
            .collect();

        Ok(Some(Arc::new(result) as ArrayRef))
    }
}
