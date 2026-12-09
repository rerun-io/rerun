//! Moves the source of each `VisualizerComponentMapping` into its `sources` list.
//!
//! A mapping `{ target, source_kind, source_component, selector }` becomes
//! `{ target, sources: [{ kind, source, selector }] }`.

use std::sync::Arc;

use arrow::array::{
    Array as _, ArrayRef, AsArray as _, ListArray, RecordBatch, RecordBatchOptions, StructArray,
};
use arrow::buffer::OffsetBuffer;
use arrow::datatypes::{DataType, Field, FieldRef, Fields, Schema};
use re_log::ResultExt as _;

pub struct Migration;

impl super::Migration for Migration {
    const SOURCE_VERSION: semver::Version = semver::Version::new(0, 1, 5);
    const TARGET_VERSION: semver::Version = semver::Version::new(0, 1, 6);

    fn migrate(batch: RecordBatch) -> RecordBatch {
        migrate_component_mapping_sources(batch)
    }
}

const COMPONENT_TYPE: &str = "rerun.blueprint.components.VisualizerComponentMapping";

/// The only component with the type [`COMPONENT_TYPE`].
const COMPONENT: &str = "VisualizerInstruction:component_map";

/// Whether `field` has the type [`COMPONENT_TYPE`], or is [`COMPONENT`] when it has no type.
fn is_mapping_field(field: &Field) -> bool {
    let metadata = field.metadata();
    match metadata.get("rerun:component_type") {
        Some(component_type) => component_type == COMPONENT_TYPE,
        None => metadata
            .get("rerun:component")
            .is_some_and(|component| component == COMPONENT),
    }
}

/// The fields of the mapping struct, if `datatype` is a list of mappings with `source_kind`.
fn old_mapping_fields(datatype: &DataType) -> Option<&Fields> {
    let DataType::List(item) = datatype else {
        return None;
    };
    let DataType::Struct(fields) = item.data_type() else {
        return None;
    };
    fields.find("source_kind").is_some().then_some(fields)
}

/// Rewrites every `VisualizerComponentMapping` column of `batch` whose mappings have `source_kind`.
#[tracing::instrument(level = "trace", skip_all)]
fn migrate_component_mapping_sources(batch: RecordBatch) -> RecordBatch {
    if !batch
        .schema()
        .fields()
        .iter()
        .any(|field| is_mapping_field(field) && old_mapping_fields(field.data_type()).is_some())
    {
        return batch;
    }

    re_log::debug_once!("Migrating VisualizerComponentMapping to a list of sources");

    let (schema, columns, row_count) = batch.into_parts();

    let (new_fields, new_columns): (Vec<FieldRef>, Vec<ArrayRef>) =
        std::iter::zip(schema.fields().iter(), columns)
            .map(|(field, column)| {
                if is_mapping_field(field) && old_mapping_fields(field.data_type()).is_some() {
                    if let Some(migrated) = migrate_column(&column) {
                        let new_field = Arc::new(
                            Field::new(
                                field.name(),
                                migrated.data_type().clone(),
                                field.is_nullable(),
                            )
                            .with_metadata(field.metadata().clone()),
                        );
                        return (new_field, migrated);
                    }
                    re_log::warn_once!(
                        "Unexpected datatype {} for {COMPONENT_TYPE}, it won't be migrated",
                        column.data_type()
                    );
                }
                (field.clone(), column)
            })
            .unzip();

    let new_schema = Arc::new(Schema::new_with_metadata(
        new_fields,
        schema.metadata().clone(),
    ));

    RecordBatch::try_new_with_options(
        new_schema.clone(),
        new_columns,
        &RecordBatchOptions::default().with_row_count(Some(row_count)),
    )
    .ok_or_log_error()
    .unwrap_or_else(|| RecordBatch::new_empty(new_schema))
}

/// Converts a list of mappings with `source_kind` to a list of mappings with one source each.
///
/// The struct fields keep their arrays.
/// Returns `None` if a struct field is missing.
fn migrate_column(column: &ArrayRef) -> Option<ArrayRef> {
    let DataType::List(item_field) = column.data_type() else {
        return None;
    };
    let list = column.as_list_opt::<i32>()?;
    let mappings = list.values().as_struct_opt()?;

    let target = mappings.column_by_name("target")?;
    let kind = mappings.column_by_name("source_kind")?;
    let source = mappings.column_by_name("source_component")?;
    let selector = mappings.column_by_name("selector")?;

    let source_fields = Fields::from(vec![
        Field::new("kind", kind.data_type().clone(), false),
        Field::new("source", source.data_type().clone(), true),
        Field::new("selector", selector.data_type().clone(), true),
    ]);
    let sources = StructArray::try_new(
        source_fields.clone(),
        vec![kind.clone(), source.clone(), selector.clone()],
        None,
    )
    .ok_or_log_error()?;

    // One source per mapping.
    let sources_field = Arc::new(Field::new("item", DataType::Struct(source_fields), false));
    let sources = ListArray::try_new(
        sources_field,
        OffsetBuffer::from_lengths(std::iter::repeat_n(1, mappings.len())),
        Arc::new(sources),
        None,
    )
    .ok_or_log_error()?;

    let mapping_fields = Fields::from(vec![
        Field::new("target", target.data_type().clone(), false),
        Field::new("sources", sources.data_type().clone(), false),
    ]);
    let new_mappings = StructArray::try_new(
        mapping_fields.clone(),
        vec![target.clone(), Arc::new(sources)],
        mappings.nulls().cloned(),
    )
    .ok_or_log_error()?;

    let new_list = ListArray::try_new(
        Arc::new(Field::new(
            item_field.name(),
            DataType::Struct(mapping_fields),
            item_field.is_nullable(),
        )),
        list.offsets().clone(),
        Arc::new(new_mappings),
        list.nulls().cloned(),
    )
    .ok_or_log_error()?;

    Some(Arc::new(new_list))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use arrow::array::{Int64Array, StringArray, UInt8Array};

    use super::*;
    use crate::{BatchType, SorbetSchema, migrate_record_batch};

    fn old_mappings() -> ArrayRef {
        let fields = Fields::from(vec![
            Field::new("target", DataType::Utf8, false),
            Field::new("source_kind", DataType::UInt8, false),
            Field::new("source_component", DataType::Utf8, true),
            Field::new("selector", DataType::Utf8, true),
        ]);
        let mappings = StructArray::try_new(
            fields.clone(),
            vec![
                Arc::new(StringArray::from(vec![
                    "Points2D:positions",
                    "Points2D:radii",
                ])),
                Arc::new(UInt8Array::from(vec![1, 3])),
                Arc::new(StringArray::from(vec![Some("position"), None])),
                Arc::new(StringArray::from(vec![Some(".xy"), None])),
            ],
            None,
        )
        .unwrap();
        // One row with both mappings, and a null row.
        Arc::new(
            ListArray::try_new(
                Arc::new(Field::new_list_field(DataType::Struct(fields), true)),
                OffsetBuffer::from_lengths([2, 0]),
                Arc::new(mappings),
                Some(vec![true, false].into()),
            )
            .unwrap(),
        )
    }

    /// The datatype of a `VisualizerComponentMapping` column with `sources`.
    fn mapping_column_type() -> DataType {
        let source_fields = Fields::from(vec![
            Field::new("kind", DataType::UInt8, false),
            Field::new("source", DataType::Utf8, true),
            Field::new("selector", DataType::Utf8, true),
        ]);
        let mapping_fields = Fields::from(vec![
            Field::new("target", DataType::Utf8, false),
            Field::new(
                "sources",
                DataType::List(Arc::new(Field::new(
                    "item",
                    DataType::Struct(source_fields),
                    false,
                ))),
                false,
            ),
        ]);
        DataType::List(Arc::new(Field::new_list_field(
            DataType::Struct(mapping_fields),
            true,
        )))
    }

    fn other_field() -> Field {
        Field::new("other", DataType::Int64, false).with_metadata(HashMap::from([(
            "rerun:kind".to_owned(),
            "index".to_owned(),
        )]))
    }

    fn other_column() -> ArrayRef {
        Arc::new(Int64Array::from(vec![1, 2]))
    }

    /// A blueprint batch at `sorbet_version` with a component map column with `source_kind` mappings.
    fn old_batch(sorbet_version: &semver::Version) -> RecordBatch {
        let mapping_field = Field::new(
            "VisualizerInstruction:component_map",
            old_mappings().data_type().clone(),
            true,
        )
        .with_metadata(HashMap::from([
            ("rerun:component_type".to_owned(), COMPONENT_TYPE.to_owned()),
            ("rerun:kind".to_owned(), "component".to_owned()),
        ]));

        RecordBatch::try_new_with_options(
            Arc::new(Schema::new_with_metadata(
                vec![mapping_field, other_field()],
                HashMap::from([("sorbet:version".to_owned(), sorbet_version.to_string())]),
            )),
            vec![old_mappings(), other_column()],
            &RecordBatchOptions::default().with_row_count(Some(2)),
        )
        .unwrap()
    }

    /// A blueprint chunk from the Sorbet version before `sources` has a component map column with `source_kind` mappings, and a null row.
    /// The migration moves the source of each mapping into a `sources` list with one entry.
    /// Other columns stay unchanged, and a migrated column stays the same when migrated again.
    #[test]
    fn old_mappings_get_one_source_each() {
        let migrated =
            migrate_record_batch(old_batch(&semver::Version::new(0, 1, 5)), BatchType::Chunk);

        let schema = migrated.schema();
        assert_eq!(
            schema.metadata().get("sorbet:version"),
            Some(&SorbetSchema::METADATA_VERSION.to_string())
        );
        assert_eq!(schema.field(0).data_type(), &mapping_column_type());
        assert_eq!(
            schema.field(0).metadata().get("rerun:component_type"),
            Some(&COMPONENT_TYPE.to_owned())
        );
        assert_eq!(schema.field(1), &other_field());
        assert_eq!(migrated.column(1), &other_column());

        let list = migrated.column(0).as_list::<i32>();
        assert!(list.is_valid(0));
        assert!(list.is_null(1));

        let mappings = list.values().as_struct();
        let sources = mappings.column_by_name("sources").unwrap().as_list::<i32>();
        assert_eq!(sources.value_offsets(), &[0, 1, 2]);
        let sources = sources.values().as_struct();
        assert_eq!(
            sources
                .column_by_name("kind")
                .unwrap()
                .as_primitive::<arrow::datatypes::UInt8Type>()
                .values(),
            &[1, 3]
        );
        assert_eq!(
            sources
                .column_by_name("source")
                .unwrap()
                .as_string::<i32>()
                .iter()
                .collect::<Vec<_>>(),
            vec![Some("position"), None]
        );
        assert_eq!(
            sources
                .column_by_name("selector")
                .unwrap()
                .as_string::<i32>()
                .iter()
                .collect::<Vec<_>>(),
            vec![Some(".xy"), None]
        );

        assert_eq!(
            migrate_component_mapping_sources(migrated.clone()),
            migrated
        );
    }

    /// A batch at the Sorbet version with `sources` is not migrated, even if its mappings have `source_kind`.
    #[test]
    fn mappings_at_new_version_stay_unchanged() {
        let batch = old_batch(&semver::Version::new(0, 1, 6));

        assert_eq!(migrate_record_batch(batch.clone(), BatchType::Chunk), batch);
    }
}
