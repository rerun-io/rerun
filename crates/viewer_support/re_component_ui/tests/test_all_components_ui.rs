#![expect(clippy::unwrap_used)]
#![expect(clippy::print_stdout)] // This is only a test

use std::collections::HashSet;
use std::fmt::Formatter;
use std::fs;
use std::sync::Arc;

use arrow::array::ArrayRef;
use arrow::datatypes::DataType;
use egui_kittest::{SnapshotError, SnapshotOptions};
use itertools::Itertools as _;
use nohash_hasher::IntSet;
use re_component_ui::create_component_ui_registry;
use re_log_types::EntityPath;
use re_sdk_types::ComponentDescriptor;
use re_sdk_types::blueprint::components::{ComponentColumnSelector, QueryExpression};
use re_sdk_types::components::{self, GraphEdge, GraphNode, ImageFormat, Text};
use re_sdk_types::encodings::{ChannelDatatype, PixelFormat};
use re_test_context::TestContext;
use re_types_core::reflection::Reflection;
use re_types_core::{Component, ComponentBatch, ComponentType};
use re_ui::{UiExt as _, list_item};
use re_viewer_context::external::re_chunk_store::external::re_chunk;
use re_viewer_context::{UiLayout, ViewerContext};

/// Test case master list.
///
/// Edit this function to fine-tune the list of test cases. By default, every component in the
/// [`Reflection`] will be added to the list using their placeholder content. You can both exclude
/// components from that list and add test cases with custom component values.
fn test_cases(reflection: &Reflection) -> Vec<TestCase> {
    //
    // ADD YOUR CUSTOM TEST CASES HERE!
    //

    let custom_test_cases = [
        TestCase::from_component(
            ComponentColumnSelector::new(
                &EntityPath::from("/world"),
                "rerun.components.Position3D".to_owned(),
            ),
            "simple",
        ),
        TestCase::from_component(
            components::EntityPath::from("/world/robot/camera"),
            "simple",
        ),
        TestCase::from_component(GraphNode::from("graph_node"), "simple"),
        TestCase::from_component(GraphEdge::from(("node_a", "node_b")), "simple"),
        TestCase::from_component(ImageFormat::rgb8([640, 480]), "rgb8"),
        TestCase::from_component(ImageFormat::rgba8([640, 480]), "rgba8"),
        TestCase::from_component(
            ImageFormat::depth([640, 480], ChannelDatatype::F32),
            "depth_f32",
        ),
        TestCase::from_component(
            ImageFormat::segmentation([640, 480], ChannelDatatype::U32),
            "segmentation_u32",
        ),
        TestCase::from_component(
            ImageFormat::from_pixel_format([640, 480], PixelFormat::NV12),
            "nv12",
        ),
        TestCase::from_component(QueryExpression::from("+ /world/**"), "simple"),
        TestCase::from_component(Text::from("Hello World!"), "simple"),
        TestCase::from_component(
            components::Url::from(
                "rerun+http://localhost:51234/entry/00000000000000000000000000000001",
            ),
            "entry",
        ),
        TestCase::from_component(components::EntryKind::Dataset, "dataset"),
        TestCase::from_component(components::Flag::from(true), "flagged"),
        TestCase::from_component(components::Flag::from(false), "not_flagged"),
        TestCase::from_component(components::Bool::from(true), "true"),
        TestCase::from_component(components::Bool::from(false), "false"),
        TestCase::from_arrow(
            components::LayerName::name(),
            arrow::array::StringArray::from(vec!["base", "properties", "annotations"]),
            "three_layers",
        ),
        TestCase::from_arrow(
            ComponentType::from("any_value"),
            arrow::array::ListArray::new(
                arrow::datatypes::Field::new("item", arrow::datatypes::DataType::Float64, false)
                    .into(),
                arrow::buffer::OffsetBuffer::from_lengths([3]),
                Arc::new(arrow::array::Float64Array::from(vec![1.2, 3.4, 5.6])),
                None,
            ),
            "any_value_f64",
        ),
        TestCase::from_arrow(
            ComponentType::from("custom_string"),
            arrow::array::StringArray::from(vec!["Hello World!"]),
            "any_value_string",
        ),
        TestCase::from_arrow(
            ComponentType::from("custom_url_string"),
            arrow::array::StringArray::from(vec!["https://rerun.com"]),
            "any_value_url_string",
        ),
        //TODO(ab): this will look like the previous test case, but we eventually would like to have
        // a specific icon for it, so we already have a test case for it :)
        TestCase::from_arrow(
            ComponentType::from("custom_catalog_string"),
            arrow::array::StringArray::from(vec!["rerun://rerun.com:1234/catalog"]),
            "any_value_url_string",
        ),
        TestCase::from_arrow(
            ComponentType::from("custom_empty_array"),
            arrow::array::UInt8Array::from(vec![] as Vec<u8>),
            "any_value_empty_array",
        ),
        TestCase::from_arrow(
            ComponentType::from("custom_small_array"),
            arrow::array::UInt8Array::from(vec![42; 10]),
            "any_value_small_array",
        ),
        TestCase::from_arrow(
            ComponentType::from("custom_large_blob"),
            arrow::array::UInt8Array::from(vec![42; 3001]),
            "any_value_large_blob",
        ),
        TestCase::from_arrow(
            ComponentType::from("custom_struct_array"),
            arrow::array::StructArray::from(vec![
                (
                    Arc::new(arrow::datatypes::Field::new("a", DataType::Utf8, false)),
                    Arc::new(arrow::array::StringArray::from(vec!["foo", "bar"])) as ArrayRef,
                ),
                (
                    Arc::new(arrow::datatypes::Field::new("b", DataType::Boolean, false)),
                    Arc::new(arrow::array::BooleanArray::from(vec![true, false])) as ArrayRef,
                ),
                (
                    Arc::new(arrow::datatypes::Field::new("c", DataType::Int32, false)),
                    Arc::new(arrow::array::Int32Array::from(vec![42, 17])) as ArrayRef,
                ),
            ]),
            "any_value_struct_array",
        ),
        TestCase::from_arrow(
            ComponentType::from("custom_struct_array_single_element"),
            arrow::array::StructArray::from(vec![
                (
                    Arc::new(arrow::datatypes::Field::new("a", DataType::Utf8, false)),
                    Arc::new(arrow::array::StringArray::from(vec!["foo"])) as ArrayRef,
                ),
                (
                    Arc::new(arrow::datatypes::Field::new("b", DataType::Boolean, false)),
                    Arc::new(arrow::array::BooleanArray::from(vec![true])) as ArrayRef,
                ),
                (
                    Arc::new(arrow::datatypes::Field::new("c", DataType::Int32, false)),
                    Arc::new(arrow::array::Int32Array::from(vec![42])) as ArrayRef,
                ),
            ]),
            "any_value_struct_array_single_element",
        ),
    ];

    //
    // EXCLUDE COMPONENTS FROM THE PLACEHOLDER LIST HERE!
    //

    let excluded_components = std::iter::chain(
        [
            // TODO(#6661): these components still have special treatment via `DataUi` and
            // `EntityDatatUi`. The hooks are registered by `re_data_ui::register_component_uis`, which
            // is not available here. So basically no point testing them here.
            re_sdk_types::components::AnnotationContext::name(),
            re_sdk_types::components::Blob::name(),
            re_sdk_types::components::ClassId::name(),
            re_sdk_types::components::ImageBuffer::name(), // this one is not technically handled by `DataUi`, but should get a custom ui first (it's using default ui right now).
            re_sdk_types::components::KeypointId::name(),
            re_sdk_types::components::TensorData::name(),
            //
            // The thumbnail UI needs a row id and decoded image data.
            re_sdk_types::components::Thumbnail::name(),
            //
            // no need to clutter the tests with these internal blueprint types
            re_sdk_types::blueprint::components::ActiveTab::name(),
            re_sdk_types::blueprint::components::AutoLayout::name(),
            re_sdk_types::blueprint::components::AutoViews::name(),
            re_sdk_types::blueprint::components::ColumnShare::name(),
            re_sdk_types::blueprint::components::IncludedContent::name(),
            re_sdk_types::blueprint::components::PanelState::name(),
            re_sdk_types::blueprint::components::RootContainer::name(),
            re_sdk_types::blueprint::components::RowShare::name(),
            re_sdk_types::blueprint::components::ViewMaximized::name(),
            re_sdk_types::blueprint::components::ViewOrigin::name(),
            re_sdk_types::blueprint::components::ViewerRecommendationHash::name(),
            re_sdk_types::blueprint::components::VisualizerInstructionId::name(),
        ],
        // Exclude components that have custom test cases.
        custom_test_cases
            .iter()
            .map(|test_case| test_case.component_type),
    )
    .collect::<IntSet<_>>();

    //
    // Placeholder test cases for all components.
    //

    let placeholder_test_cases = reflection
        .components
        .keys()
        .filter(|component_type| !excluded_components.contains(*component_type))
        .map(|&component_type| {
            let component_data = placeholder_for_component(reflection, component_type).unwrap();
            TestCase {
                label: "placeholder",
                component_type,
                component_data,
            }
        });

    std::iter::chain(placeholder_test_cases, custom_test_cases)
        .sorted_by(|left, right| {
            left.component_type
                .short_name()
                .cmp(right.component_type.short_name())
                .then_with(|| left.label.cmp(right.label))
        })
        .collect_vec()
}

// ---

const NUM_SHARDS: usize = 4;

#[test]
pub fn test_all_components_ui_narrow_dark_0() {
    run_component_tests_shard(
        200.0,
        egui::Theme::Dark,
        "tests/snapshots/all_components_list_item_narrow_dark",
        0,
    );
}

#[test]
pub fn test_all_components_ui_narrow_dark_1() {
    run_component_tests_shard(
        200.0,
        egui::Theme::Dark,
        "tests/snapshots/all_components_list_item_narrow_dark",
        1,
    );
}

#[test]
pub fn test_all_components_ui_narrow_dark_2() {
    run_component_tests_shard(
        200.0,
        egui::Theme::Dark,
        "tests/snapshots/all_components_list_item_narrow_dark",
        2,
    );
}

#[test]
pub fn test_all_components_ui_narrow_dark_3() {
    run_component_tests_shard(
        200.0,
        egui::Theme::Dark,
        "tests/snapshots/all_components_list_item_narrow_dark",
        3,
    );
}

#[test]
pub fn test_all_components_ui_wide_light_0() {
    run_component_tests_shard(
        600.0,
        egui::Theme::Light,
        "tests/snapshots/all_components_list_item_wide_light",
        0,
    );
}

#[test]
pub fn test_all_components_ui_wide_light_1() {
    run_component_tests_shard(
        600.0,
        egui::Theme::Light,
        "tests/snapshots/all_components_list_item_wide_light",
        1,
    );
}

#[test]
pub fn test_all_components_ui_wide_light_2() {
    run_component_tests_shard(
        600.0,
        egui::Theme::Light,
        "tests/snapshots/all_components_list_item_wide_light",
        2,
    );
}

#[test]
pub fn test_all_components_ui_wide_light_3() {
    run_component_tests_shard(
        600.0,
        egui::Theme::Light,
        "tests/snapshots/all_components_list_item_wide_light",
        3,
    );
}

fn run_component_tests_shard(width: f32, theme: egui::Theme, output_dir: &str, shard: usize) {
    let test_context = get_test_context();
    let all_test_cases = test_cases(&test_context.reflection.read());
    let snapshot_options =
        re_ui::testing::default_snapshot_options_for_ui().output_path(output_dir);

    if shard == 0 {
        check_for_unused_snapshots(&all_test_cases, &snapshot_options);
    }

    let shard_cases = all_test_cases
        .into_iter()
        .enumerate()
        .filter(|(index, _)| index % NUM_SHARDS == shard)
        .map(|(_, test_case)| test_case)
        .collect_vec();

    let results = shard_cases
        .iter()
        .map(|test_case| {
            test_single_component_ui_as_list_item(
                &test_context,
                test_case,
                width,
                theme,
                &snapshot_options,
            )
        })
        .collect_vec();

    check_and_print_results(&shard_cases, &results);
}

fn test_single_component_ui_as_list_item(
    test_context: &TestContext,
    test_case: &TestCase,
    ui_width: f32,
    theme: egui::Theme,
    _snapshot_options: &SnapshotOptions,
) -> Result<(), SnapshotError> {
    let actual_ui = |ctx: &ViewerContext<'_>, ui: &mut egui::Ui| {
        ui.list_item_flat_noninteractive(
            list_item::PropertyContent::new(test_case.component_type.short_name()).value_fn(
                |ui, _| {
                    ctx.component_ui_registry().component_ui_raw(
                        &ctx.active_recording_store_view_context(),
                        ui,
                        UiLayout::List,
                        &EntityPath::root(),
                        &ComponentDescriptor {
                            component: test_case.label.into(),
                            archetype: None,
                            component_type: Some(test_case.component_type),
                        },
                        None,
                        &re_viewer_context::VisualizerComponentSource::identity(
                            test_case.label.into(),
                        ),
                        &*test_case.component_data,
                    );
                },
            ),
        );
    };

    let mut harness = test_context
        .setup_kittest_for_rendering_ui([ui_width, 40.0])
        .with_theme(theme)
        .build_ui(|ui| {
            test_context.run(&ui.ctx().clone(), |ctx| {
                ui.full_span_scope(ui.max_rect().x_range(), |ui| {
                    list_item::list_item_scope(ui, "list_item_scope", |ui| {
                        actual_ui(ctx, ui);
                    });
                });
            });
        });

    harness.run();
    harness.try_snapshot_options(format!("{test_case}"), _snapshot_options)
}

// ---

/// Description of a single test case.
struct TestCase {
    /// Label for the test case.
    ///
    /// Labels must be unique per component.
    label: &'static str,

    /// The component this test case refers to.
    component_type: ComponentType,

    /// The data for that component.
    component_data: ArrayRef,
}

impl std::fmt::Display for TestCase {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}_{}", self.component_type.short_name(), self.label)
    }
}

impl TestCase {
    #[expect(clippy::needless_pass_by_value)]
    fn from_component<C: Component>(component: C, label: &'static str) -> Self {
        let component_type = C::name();
        let component_data = ComponentBatch::to_arrow(&component).unwrap();
        Self {
            label,
            component_type,
            component_data,
        }
    }

    fn from_arrow(
        component_type: ComponentType,
        component_data: impl arrow::array::Array + 'static,
        label: &'static str,
    ) -> Self {
        Self {
            label,
            component_type,
            component_data: Arc::new(component_data),
        }
    }
}

/// Ensures that we don't have a dangling snapshot image that is no longer used.
///
/// This assumes that each snapshot image is named after `TestCase` display impl.
fn check_for_unused_snapshots(test_cases: &[TestCase], snapshot_options: &SnapshotOptions) {
    let ok_file_names = test_cases
        .iter()
        .map(ToString::to_string)
        .collect::<HashSet<_>>();

    for entry in fs::read_dir(&snapshot_options.output_path).unwrap() {
        let path = entry.unwrap().path();

        if !path.is_file() {
            continue;
        }

        let file_name = path.file_name().unwrap().to_string_lossy().to_string();

        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            && !file_name.ends_with(".diff.png")
            && !file_name.ends_with(".new.png")
            && !file_name.ends_with(".old.png")
            && !ok_file_names.contains(file_name.strip_suffix(".png").unwrap())
        {
            panic!(
                "File {} does not belong to any known test",
                path.to_string_lossy()
            )
        }
    }
}

/// Pretty prints a list of test cases with the OK/NOK result and panics if any of the tests failed.
fn check_and_print_results(test_cases: &[TestCase], results: &[Result<(), SnapshotError>]) {
    let component_type_width = test_cases
        .iter()
        .map(|test_case| test_case.component_type.short_name().len())
        .max()
        .unwrap();

    let label_width = test_cases
        .iter()
        .map(|test_case| test_case.label.len())
        .max()
        .unwrap();

    for (test_case, result) in std::iter::zip(test_cases, results) {
        match result {
            Ok(()) => println!(
                "{:>component_type_width$}[{:label_width$}] OK",
                test_case.component_type.short_name(),
                test_case.label,
            ),
            Err(err) => println!(
                "{:>component_type_width$}[{:label_width$}] ERR {}",
                test_case.component_type.short_name(),
                test_case.label,
                err,
            ),
        }
    }

    assert!(
        results.iter().all(Result::is_ok),
        "Some test cases failed, see previous output."
    );
}

/// Create a [`TestContext`] with a fully populated component ui registry.
// TODO(ab): It would be nice to generalize this utility. However, TestContext current lives in
// re_viewer_context, which cannot depend on re_component_ui.
fn get_test_context() -> TestContext {
    let mut test_context = TestContext::new();
    test_context.component_ui_registry = create_component_ui_registry();
    test_context
}

/// Get some placeholder data for the provided component.
///
/// This is a simpler version of [`ViewerContext::placeholder_for`] which doesn't attempt to infer
/// datatypes from store contents. As a result, it will fail for user-defined components, which is
/// fine as we only test built-in components here.
fn placeholder_for_component(
    reflection: &Reflection,
    component: re_chunk::ComponentType,
) -> Option<ArrayRef> {
    let datatype = if let Some(reflection) = reflection.components.get(&component) {
        if let Some(placeholder) = reflection.custom_placeholder.as_ref() {
            return Some(placeholder.clone());
        }
        Some(reflection.datatype.clone())
    } else {
        None
    };

    datatype.map(|datatype| re_sdk_types::reflection::generic_placeholder_for_datatype(&datatype))
}
