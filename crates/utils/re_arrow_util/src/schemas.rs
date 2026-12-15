use std::borrow::Borrow;
use std::sync::Arc;

use arrow::datatypes::{DataType, Field, FieldRef, Fields, Schema};
use arrow::error::ArrowError;

/// Merges `from` into `into`, widening as [`Field::try_merge`] allows.
///
/// A struct child that only one side has comes out nullable, at any depth: rows from the side
/// that lacks it are read back with nulls there.
/// [`Field::try_merge`] keeps such a child as the other side declares it, possibly non-nullable.
///
/// On error, `into` is unchanged.
pub fn try_merge_field(into: &mut FieldRef, from: &Field) -> Result<(), ArrowError> {
    if into.as_ref() == from {
        return Ok(());
    }

    let mut merged = into.as_ref().clone();
    merged.try_merge(from)?;
    if let Some(data_type) =
        nullable_one_sided_children(merged.data_type(), into.data_type(), from.data_type())
    {
        merged.set_data_type(data_type);
    }
    *into = Arc::new(merged);
    Ok(())
}

/// `merged` with every struct child that only one of `lhs` and `rhs` has marked nullable, or `None`
/// if no child needs it.
fn nullable_one_sided_children(
    merged: &DataType,
    lhs: &DataType,
    rhs: &DataType,
) -> Option<DataType> {
    match (merged, lhs, rhs) {
        (DataType::Struct(merged), DataType::Struct(lhs), DataType::Struct(rhs)) => {
            let mut changed = false;
            let children: Fields = merged
                .iter()
                .map(|child| {
                    let new_child = if let (Some((_, lhs)), Some((_, rhs))) =
                        (lhs.find(child.name()), rhs.find(child.name()))
                    {
                        nullable_one_sided_children(
                            child.data_type(),
                            lhs.data_type(),
                            rhs.data_type(),
                        )
                        .map(|data_type| child.as_ref().clone().with_data_type(data_type))
                    } else {
                        (!child.is_nullable()).then(|| child.as_ref().clone().with_nullable(true))
                    };
                    if let Some(new_child) = new_child {
                        changed = true;
                        Arc::new(new_child)
                    } else {
                        child.clone()
                    }
                })
                .collect();
            changed.then_some(DataType::Struct(children))
        }

        (DataType::List(merged), DataType::List(lhs), DataType::List(rhs)) => {
            nullable_one_sided_children(merged.data_type(), lhs.data_type(), rhs.data_type()).map(
                |data_type| {
                    DataType::List(Arc::new(merged.as_ref().clone().with_data_type(data_type)))
                },
            )
        }

        (DataType::LargeList(merged), DataType::LargeList(lhs), DataType::LargeList(rhs)) => {
            nullable_one_sided_children(merged.data_type(), lhs.data_type(), rhs.data_type()).map(
                |data_type| {
                    DataType::LargeList(Arc::new(merged.as_ref().clone().with_data_type(data_type)))
                },
            )
        }

        _ => None,
    }
}

/// Merges schemas field by field, widening fields as [`try_merge_field`] allows.
///
/// Fields keep the order in which they are first seen, so the order of `schemas` decides the order
/// of the result.
///
/// This is how the schemas of a dataset's layers combine into a dataset or segment schema, and
/// servers and clients must all merge this way to agree on its fields and their types.
///
/// Unlike [`Schema::try_merge`], top-level metadata is dropped instead of merged, so schemas whose
/// fields are compatible always merge, whatever metadata they carry.
pub fn merge_schema_fields<S: Borrow<Schema>>(
    schemas: impl IntoIterator<Item = S>,
) -> Result<Schema, ArrowError> {
    let mut merger = SchemaFieldsMerger::default();
    for schema in schemas {
        merger = merger.try_merge(schema.borrow())?;
    }
    Ok(merger.finish())
}

/// Merges fields as [`merge_schema_fields`] does, and top-level metadata as
/// [`Schema::try_merge`] does.
///
/// Fails on conflicting metadata values for the same key, as [`Schema::try_merge`] does.
pub fn merge_schemas(schemas: Vec<Schema>) -> Result<Schema, ArrowError> {
    let fields = merge_schema_fields(&schemas)?;
    let metadata = Schema::try_merge(schemas)?.metadata;
    Ok(fields.with_metadata(metadata))
}

/// Streaming version of [`merge_schema_fields`].
#[derive(Default)]
#[must_use]
pub struct SchemaFieldsMerger {
    fields: Vec<FieldRef>,
}

impl SchemaFieldsMerger {
    /// Merges the fields of `schema` into the fields merged so far.
    ///
    /// Consumes the merger because a failed merge may leave some fields of `schema` merged.
    pub fn try_merge(mut self, schema: &Schema) -> Result<Self, ArrowError> {
        for field in schema.fields() {
            if let Some(existing) = self.fields.iter_mut().find(|f| f.name() == field.name()) {
                if !Arc::ptr_eq(existing, field) {
                    try_merge_field(existing, field)?;
                }
            } else {
                self.fields.push(Arc::clone(field));
            }
        }
        Ok(self)
    }

    /// The merged schema, without top-level metadata.
    pub fn finish(self) -> Schema {
        Schema::new_with_metadata(self.fields, Default::default())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn schema(fields: Vec<Field>, metadata: &[(&str, &str)]) -> Schema {
        Schema::new_with_metadata(
            fields,
            metadata
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn matches_try_merge_without_top_level_metadata() {
        let lhs = schema(
            vec![
                Field::new("a", DataType::Int32, false),
                Field::new("b", DataType::Utf8, true),
            ],
            &[],
        );
        let rhs = schema(
            vec![
                Field::new("c", DataType::Float64, true),
                Field::new("a", DataType::Int32, true),
            ],
            &[],
        );

        assert_eq!(
            merge_schema_fields([&lhs, &rhs]).unwrap(),
            Schema::try_merge([lhs, rhs]).unwrap()
        );
    }

    #[test]
    fn drops_top_level_metadata() {
        let lhs = schema(vec![Field::new("a", DataType::Int32, true)], &[("k", "1")]);
        let rhs = schema(vec![Field::new("a", DataType::Int32, true)], &[("k", "2")]);

        let merged = merge_schema_fields([lhs, rhs]).unwrap();
        assert_eq!(merged.metadata, HashMap::new());
        assert_eq!(merged.fields().len(), 1);
    }

    #[test]
    fn rejects_incompatible_fields() {
        let lhs = schema(vec![Field::new("a", DataType::Int32, true)], &[]);
        let rhs = schema(vec![Field::new("a", DataType::Utf8, true)], &[]);

        assert!(merge_schema_fields([lhs, rhs]).is_err());
    }

    fn struct_of(children: Vec<Field>) -> DataType {
        DataType::Struct(children.into())
    }

    fn merged_children(merged: &Schema) -> &Fields {
        let DataType::Struct(children) = merged.field(0).data_type() else {
            panic!("expected a struct, got {}", merged.field(0).data_type());
        };
        children
    }

    #[test]
    fn struct_child_added_by_one_side_becomes_nullable() {
        let old = schema(
            vec![Field::new(
                "msg",
                struct_of(vec![Field::new("id", DataType::Int32, false)]),
                true,
            )],
            &[],
        );
        let new = schema(
            vec![Field::new(
                "msg",
                struct_of(vec![
                    Field::new("id", DataType::Int32, false),
                    Field::new("source", DataType::Utf8, false),
                ]),
                true,
            )],
            &[],
        );

        for merged in [
            merge_schema_fields([&old, &new]).unwrap(),
            merge_schema_fields([&new, &old]).unwrap(),
        ] {
            let children = merged_children(&merged);
            assert!(!children[0].is_nullable(), "`id` is on both sides");
            assert_eq!(children[1].name(), "source");
            assert!(children[1].is_nullable(), "`source` is missing on one side");
        }
    }

    #[test]
    fn struct_child_on_every_side_keeps_its_nullability() {
        let lhs = schema(
            vec![Field::new(
                "msg",
                struct_of(vec![
                    Field::new("id", DataType::Int32, false),
                    Field::new("a", DataType::Int32, true),
                ]),
                true,
            )],
            &[],
        );
        let rhs = schema(
            vec![Field::new(
                "msg",
                struct_of(vec![Field::new("id", DataType::Int32, false)]),
                true,
            )],
            &[],
        );

        let merged = merge_schema_fields([lhs, rhs]).unwrap();
        assert!(!merged_children(&merged)[0].is_nullable());
    }

    #[test]
    fn struct_child_added_inside_a_list_of_structs_becomes_nullable() {
        let list_of = |children: Vec<Field>| {
            DataType::List(Arc::new(Field::new("item", struct_of(children), true)))
        };
        let old = schema(
            vec![Field::new(
                "msg",
                list_of(vec![Field::new("id", DataType::Int32, false)]),
                true,
            )],
            &[],
        );
        let new = schema(
            vec![Field::new(
                "msg",
                list_of(vec![
                    Field::new("id", DataType::Int32, false),
                    Field::new(
                        "source",
                        struct_of(vec![Field::new("name", DataType::Utf8, false)]),
                        false,
                    ),
                ]),
                true,
            )],
            &[],
        );

        let merged = merge_schema_fields([old, new]).unwrap();
        let DataType::List(item) = merged.field(0).data_type() else {
            panic!("expected a list, got {}", merged.field(0).data_type());
        };
        let DataType::Struct(children) = item.data_type() else {
            panic!("expected a struct, got {}", item.data_type());
        };
        assert!(!children[0].is_nullable());
        assert!(children[1].is_nullable());
        let DataType::Struct(source_children) = children[1].data_type() else {
            panic!("expected a struct, got {}", children[1].data_type());
        };
        assert!(
            !source_children[0].is_nullable(),
            "children of a one-sided child come from one side only"
        );
    }

    #[test]
    fn grandchild_added_inside_a_shared_child_becomes_nullable() {
        let old = schema(
            vec![Field::new(
                "msg",
                struct_of(vec![Field::new(
                    "header",
                    struct_of(vec![Field::new("id", DataType::Int32, false)]),
                    false,
                )]),
                true,
            )],
            &[],
        );
        let new = schema(
            vec![Field::new(
                "msg",
                struct_of(vec![Field::new(
                    "header",
                    struct_of(vec![
                        Field::new("id", DataType::Int32, false),
                        Field::new("source", DataType::Utf8, false),
                    ]),
                    false,
                )]),
                true,
            )],
            &[],
        );

        let merged = merge_schema_fields([old, new]).unwrap();
        let header = &merged_children(&merged)[0];
        assert!(!header.is_nullable(), "`header` is on both sides");
        let DataType::Struct(header_children) = header.data_type() else {
            panic!("expected a struct, got {}", header.data_type());
        };
        assert!(!header_children[0].is_nullable());
        assert!(header_children[1].is_nullable());
    }

    #[test]
    fn null_typed_side_takes_the_typed_side_as_is() {
        let typed = struct_of(vec![Field::new("id", DataType::Int32, false)]);
        let null = schema(vec![Field::new("msg", DataType::Null, true)], &[]);
        let struct_side = schema(vec![Field::new("msg", typed.clone(), false)], &[]);

        let merged = merge_schema_fields([null, struct_side]).unwrap();
        assert!(merged.field(0).is_nullable());
        assert_eq!(merged.field(0).data_type(), &typed);
    }

    #[test]
    fn merge_schemas_keeps_metadata_and_makes_one_sided_children_nullable() {
        let old = schema(
            vec![Field::new(
                "msg",
                struct_of(vec![Field::new("id", DataType::Int32, false)]),
                true,
            )],
            &[("k", "1")],
        );
        let new = schema(
            vec![Field::new(
                "msg",
                struct_of(vec![
                    Field::new("id", DataType::Int32, false),
                    Field::new("source", DataType::Utf8, false),
                ]),
                true,
            )],
            &[("k", "1"), ("j", "2")],
        );

        let merged = merge_schemas(vec![old, new]).unwrap();
        assert!(merged_children(&merged)[1].is_nullable());
        assert_eq!(merged.metadata.get("j").map(String::as_str), Some("2"));
    }

    #[test]
    fn failed_field_merge_leaves_the_field_unchanged() {
        let mut into: FieldRef = Arc::new(Field::new("a", DataType::Int32, false));
        let before = Arc::clone(&into);

        assert!(try_merge_field(&mut into, &Field::new("a", DataType::Utf8, false)).is_err());
        assert_eq!(into, before);
    }

    #[test]
    fn no_schemas_merge_to_empty() {
        assert_eq!(
            merge_schema_fields(std::iter::empty::<Schema>()).unwrap(),
            Schema::empty()
        );
    }
}
