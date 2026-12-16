use crate::util;

use std::assert_matches;
use std::sync::Arc;

use arrow::error::ArrowError;
use re_lenses_core::{Selector, SelectorError as Error};
use util::DisplayRB;

use crate::util::fixtures;

#[test]
fn execute_nested_struct() -> Result<(), Error> {
    let array = fixtures::nested_struct_column();

    let result = ".location.x"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r"
    ┌─────────────────────┐
    │ col                 │
    │ ---                 │
    │ type: List(Float64) │
    ╞═════════════════════╡
    │ [1.0]               │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]              │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                  │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [3.0, 5.0]          │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null, 7.0]         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null, null]        │
    └─────────────────────┘
    ");

    Ok(())
}

#[test]
fn execute_literal() -> Result<(), Error> {
    let array = fixtures::nested_struct_column();

    let result = r#".location.x | "m""#.parse::<Selector>()?.execute_per_row(&array)?.unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r"
    ┌──────────────────┐
    │ col              │
    │ ---              │
    │ type: List(Utf8) │
    ╞══════════════════╡
    │ [m]              │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [m]              │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []               │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [m, m]           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [m, m]           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [m, m]           │
    └──────────────────┘
    ");

    Ok(())
}

#[test]
fn execute_identity() -> Result<(), Error> {
    let array = fixtures::nested_list_struct_column();

    let result = ".".parse::<Selector>()?.execute_per_row(&array)?.unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r#"
    ┌─────────────────────────────────────────────────────────────────────────────────────────┐
    │ col                                                                                     │
    │ ---                                                                                     │
    │ type: List(Struct("poses": non-null List(non-null Struct("x": Float64, "y": Float64)))) │
    ╞═════════════════════════════════════════════════════════════════════════════════════════╡
    │ [{poses: [{x: 1.0, y: 2.0}, {x: 3.0, y: 4.0}]}]                                         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{poses: [{x: 5.0, y: 6.0}]}]                                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{poses: []}]                                                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                                                                      │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                                                                    │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{poses: [{x: 7.0, y: null}, {x: 9.0, y: 10.0}]}]                                       │
    └─────────────────────────────────────────────────────────────────────────────────────────┘
    "#);
    Ok(())
}

#[test]
fn execute_simple_field() -> Result<(), Error> {
    let array = fixtures::nested_list_struct_column();

    let result = ".poses"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r#"
    ┌───────────────────────────────────────────────────────────────┐
    │ col                                                           │
    │ ---                                                           │
    │ type: List(List(non-null Struct("x": Float64, "y": Float64))) │
    ╞═══════════════════════════════════════════════════════════════╡
    │ [[{x: 1.0, y: 2.0}, {x: 3.0, y: 4.0}]]                        │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [[{x: 5.0, y: 6.0}]]                                          │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [[]]                                                          │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                                            │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                                          │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [[{x: 7.0, y: null}, {x: 9.0, y: 10.0}]]                      │
    └───────────────────────────────────────────────────────────────┘
    "#);

    let result = "map(.poses)"
        .parse::<Selector>()?
        .execute(Arc::new(array.clone()))?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r#"
    ┌───────────────────────────────────────────────────────────────┐
    │ col                                                           │
    │ ---                                                           │
    │ type: List(List(non-null Struct("x": Float64, "y": Float64))) │
    ╞═══════════════════════════════════════════════════════════════╡
    │ [[{x: 1.0, y: 2.0}, {x: 3.0, y: 4.0}]]                        │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [[{x: 5.0, y: 6.0}]]                                          │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [[]]                                                          │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                                            │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                                          │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [[{x: 7.0, y: null}, {x: 9.0, y: 10.0}]]                      │
    └───────────────────────────────────────────────────────────────┘
    "#);

    Ok(())
}

#[test]
fn execute_index() -> Result<(), Error> {
    let array = fixtures::nested_list_struct_column();

    let result = ".poses[0]"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r#"
    ┌────────────────────────────────────────────────┐
    │ col                                            │
    │ ---                                            │
    │ type: List(Struct("x": Float64, "y": Float64)) │
    ╞════════════════════════════════════════════════╡
    │ [{x: 1.0, y: 2.0}]                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{x: 5.0, y: 6.0}]                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]                                         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{x: 7.0, y: null}]                            │
    └────────────────────────────────────────────────┘
    "#);
    Ok(())
}

#[test]
fn execute_index_chained() -> Result<(), Error> {
    let array = fixtures::nested_list_struct_column();

    let result = ".poses[0].x"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r"
    ┌─────────────────────┐
    │ col                 │
    │ ---                 │
    │ type: List(Float64) │
    ╞═════════════════════╡
    │ [1.0]               │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [5.0]               │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]              │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                  │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [7.0]               │
    └─────────────────────┘
    ");
    Ok(())
}

#[test]
fn execute_index_to_extract_second_element() -> Result<(), Error> {
    let array = fixtures::nested_list_struct_column();

    let result = ".poses[1]"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r#"
    ┌────────────────────────────────────────────────┐
    │ col                                            │
    │ ---                                            │
    │ type: List(Struct("x": Float64, "y": Float64)) │
    ╞════════════════════════════════════════════════╡
    │ [{x: 3.0, y: 4.0}]                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]                                         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]                                         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{x: 9.0, y: 10.0}]                            │
    └────────────────────────────────────────────────┘
    "#);
    Ok(())
}

#[test]
fn execute_array_each() -> Result<(), Error> {
    let array = fixtures::nested_list_struct_column();

    let result = ".poses[]"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r#"
    ┌────────────────────────────────────────────────┐
    │ col                                            │
    │ ---                                            │
    │ type: List(Struct("x": Float64, "y": Float64)) │
    ╞════════════════════════════════════════════════╡
    │ [{x: 1.0, y: 2.0}, {x: 3.0, y: 4.0}]           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{x: 5.0, y: 6.0}]                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{x: 7.0, y: null}, {x: 9.0, y: 10.0}]         │
    └────────────────────────────────────────────────┘
    "#);
    Ok(())
}

#[test]
fn execute_parse_error() {
    let result = ".poses[".parse::<Selector>();

    assert_matches!(result, Err(Error::Parse(_)));
}

#[test]
fn execute_missing_field() {
    let array = fixtures::nested_list_struct_column();

    let result = ".nonexistent"
        .parse::<Selector>()
        .unwrap()
        .execute_per_row(&array)
        .expect("should not error");

    assert!(result.is_none(), "missing field should return None");
}

#[test]
fn execute_index_out_of_bounds() -> Result<(), Error> {
    let array = fixtures::nested_list_struct_column();

    let result = ".poses[10]"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r#"
    ┌────────────────────────────────────────────────┐
    │ col                                            │
    │ ---                                            │
    │ type: List(Struct("x": Float64, "y": Float64)) │
    ╞════════════════════════════════════════════════╡
    │ [null]                                         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]                                         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]                                         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]                                         │
    └────────────────────────────────────────────────┘
    "#);
    Ok(())
}

#[test]
fn execute_index_on_fixed_size_list() -> Result<(), Error> {
    let array = fixtures::fixed_size_list_column();

    let result = ".[1]"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @"
    ┌───────────────────┐
    │ col               │
    │ ---               │
    │ type: List(Int32) │
    ╞═══════════════════╡
    │ [2, null]         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]            │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null              │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [8]               │
    └───────────────────┘
    ");

    // A null at another position in the same row must not leak.
    let result = ".[2]"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @"
    ┌───────────────────┐
    │ col               │
    │ ---               │
    │ type: List(Int32) │
    ╞═══════════════════╡
    │ [3, 6]            │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]            │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null              │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [9]               │
    └───────────────────┘
    ");
    Ok(())
}

#[test]
fn execute_index_on_fixed_size_list_out_of_bounds() -> Result<(), Error> {
    let array = fixtures::fixed_size_list_column();

    // The length is part of the type, so this is an error rather than a column of nulls.
    let err = ".[5]".parse::<Selector>()?.execute_per_row(&array);
    assert_matches!(
        err,
        Err(Error::Runtime(
            re_lenses_core::combinators::Error::IndexOutOfBounds {
                index: 5,
                length: 3
            }
        ))
    );

    // With `?`, the error is suppressed and we get `None`.
    let result = ".[5]?".parse::<Selector>()?.execute_per_row(&array)?;
    assert!(result.is_none(), "optional index should return None");

    Ok(())
}

#[test]
fn execute_each_on_fixed_size_list() -> Result<(), Error> {
    let array = fixtures::fixed_size_list_column();

    let result = ".[]".parse::<Selector>()?.execute_per_row(&array)?.unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @"
    ┌───────────────────────┐
    │ col                   │
    │ ---                   │
    │ type: List(Int32)     │
    ╞═══════════════════════╡
    │ [1, 2, 3, 4, null, 6] │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                  │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                  │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                    │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [7, 8, 9]             │
    └───────────────────────┘
    ");
    Ok(())
}

#[test]
fn execute_optional_field() -> Result<(), Error> {
    let array = fixtures::nested_struct_column();

    // Accessing a field that doesn't exist returns `None`.
    let result = ".location.z".parse::<Selector>()?.execute_per_row(&array)?;
    assert!(result.is_none(), "missing field should return None");

    let result = ".foo.x".parse::<Selector>()?.execute_per_row(&array)?;
    assert!(result.is_none(), "missing field should return None");

    // With `?`, the missing field is suppressed and we get `None` instead.
    let result = ".location.z?"
        .parse::<Selector>()?
        .execute_per_row(&array)?;

    assert!(result.is_none(), "optional segment should return None");
    let result = ".foo?.x".parse::<Selector>()?.execute_per_row(&array)?;

    assert!(result.is_none(), "optional segment should return None");

    Ok(())
}

#[test]
fn execute_optional_each_suppressed() -> Result<(), Error> {
    let array = fixtures::nested_struct_column();

    // Without `?`, `[]` on a struct (non-list) inner type errors.
    let err = ".[]".parse::<Selector>()?.execute_per_row(&array);
    assert_matches!(
        err,
        Err(Error::Runtime(re_lenses_core::combinators::Error::Arrow(ref e)))
            if matches!(e.as_ref(), ArrowError::InvalidArgumentError(..)));

    // With `?`, the error is suppressed and we get `None`.
    let result = ".[]?".parse::<Selector>()?.execute_per_row(&array)?;
    assert!(
        result.is_none(),
        "optional each should return None on non-list inner type"
    );

    Ok(())
}

#[test]
fn execute_non_null_field() -> Result<(), Error> {
    let array = fixtures::nested_struct_column();

    // Without `!`, row 1 is `[null]` (inner null within a list)
    let without = ".location"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(without)), @r#"
    ┌────────────────────────────────────────────────┐
    │ col                                            │
    │ ---                                            │
    │ type: List(Struct("x": Float64, "y": Float64)) │
    ╞════════════════════════════════════════════════╡
    │ [{x: 1.0, y: 2.0}]                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]                                         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{x: 3.0, y: 4.0}, {x: 5.0, y: 6.0}]           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null, {x: 7.0, y: 8.0}]                       │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null, null]                                   │
    └────────────────────────────────────────────────┘
    "#);

    // With `!`, all-null rows ([null] and [null, null]) are promoted to outer nulls
    let result = ".location!"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r#"
    ┌────────────────────────────────────────────────┐
    │ col                                            │
    │ ---                                            │
    │ type: List(Struct("x": Float64, "y": Float64)) │
    ╞════════════════════════════════════════════════╡
    │ [{x: 1.0, y: 2.0}]                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{x: 3.0, y: 4.0}, {x: 5.0, y: 6.0}]           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null, {x: 7.0, y: 8.0}]                       │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                           │
    └────────────────────────────────────────────────┘
    "#);

    Ok(())
}

#[test]
fn execute_non_null_nested() -> Result<(), Error> {
    let array = fixtures::nested_struct_column();

    // Without `!`, row 1 is `[null]` (inner null within a list)
    let without = ".location"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(without)), @r#"
    ┌────────────────────────────────────────────────┐
    │ col                                            │
    │ ---                                            │
    │ type: List(Struct("x": Float64, "y": Float64)) │
    ╞════════════════════════════════════════════════╡
    │ [{x: 1.0, y: 2.0}]                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null]                                         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                                             │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                                           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [{x: 3.0, y: 4.0}, {x: 5.0, y: 6.0}]           │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null, {x: 7.0, y: 8.0}]                       │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null, null]                                   │
    └────────────────────────────────────────────────┘
    "#);

    // With `!` on the intermediate field, null locations are promoted before accessing `.x`
    let result = ".location!.x"
        .parse::<Selector>()?
        .execute_per_row(&array)?
        .unwrap();

    insta::assert_snapshot!(format!("{}", DisplayRB(result)), @r"
    ┌─────────────────────┐
    │ col                 │
    │ ---                 │
    │ type: List(Float64) │
    ╞═════════════════════╡
    │ [1.0]               │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ []                  │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [3.0, 5.0]          │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ [null, 7.0]         │
    ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
    │ null                │
    └─────────────────────┘
    ");

    Ok(())
}
