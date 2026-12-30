use egui::Role;
use egui::{NumExt as _, TextBuffer, WidgetInfo};
use egui_tiles::ContainerKind;
use itertools::Itertools as _;
use re_context_menu::{SelectionUpdateBehavior, context_menu_ui_for_item};
use re_data_ui::DataUi;
use re_data_ui::item_ui::{self, cursor_interact_with_selectable};
use re_entity_db::{EntityPath, InstancePath};
use re_log_types::{ComponentPath, EntityPathFilter, EntityPathSubs, ResolvedEntityPathFilter};
use re_sdk_types::blueprint::components::VisualizerInstructionId;
use re_sdk_types::{ComponentDescriptor, components::TransformFrameId};
use re_tracing::profile_function;
use re_ui::list_item::{self, ListItemContentButtonsExt as _, PropertyContent};
use re_ui::text_edit::autocomplete_text_edit;
use re_ui::{ComboItem, ComboItemHeader, OnResponseExt as _, UiExt as _, icons};
use re_viewer_context::{
    BlueprintContext as _, ContainerId, Contents, DataQueryResult, DataResult,
    DataResultInteractionAddress, HoverHighlight, Item, RecommendedVisualizers,
    StoreSyntaxHighlighting as _, StoreViewContext, SystemCommand, SystemCommandSender as _,
    UiLayout, ViewContext, ViewId, ViewStates, ViewSystemIdentifier, ViewerContext,
    VisualizerInstruction, VisualizerViewReport, icon_for_container_kind,
};
use re_viewport_blueprint::ViewportBlueprint;
use re_viewport_blueprint::ui::show_add_view_or_container_modal;

use crate::defaults_ui::view_components_defaults_section_ui;
use crate::item_heading_no_breadcrumbs::item_title_list_item;
use crate::item_heading_with_breadcrumbs::item_heading_with_breadcrumbs;
use crate::selection_history::SelectionHistory;
use crate::selection_history_ui::selection_history_ui;
use crate::view_entity_picker::ViewEntityPicker;
use crate::visible_time_range_ui::{
    visible_time_range_ui_for_data_result, visible_time_range_ui_for_view,
};
use crate::visualizer_ui::visualizer_ui;

// ---

/// Vertical space between the last plain item and the first section header.
/// Boundaries between sections already get this space. Plain list items give none, so we add it here.
const SPACE_BEFORE_FIRST_SECTION: f32 = 4.0;

fn default_selection_panel_width(screen_width: f32) -> f32 {
    (0.45 * screen_width).min(300.0).round()
}

/// The "Selection view" sidebar.
#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct SelectionPanel {
    #[serde(skip)]
    /// State for the "Add entity" modal.
    view_entity_modal: ViewEntityPicker,
}

impl SelectionPanel {
    pub fn show_panel(
        &mut self,
        ctx: &ViewerContext<'_>,
        viewport: &ViewportBlueprint,
        view_states: &mut ViewStates,
        ui: &mut egui::Ui,
        expanded: &mut bool,
        selection_history: &mut SelectionHistory,
    ) {
        let screen_width = ui.content_rect().width();

        let panel = egui::Panel::right("selection_view")
            .min_size(120.0)
            .default_size(default_selection_panel_width(screen_width))
            .max_size((0.65 * screen_width).round())
            .resizable(true)
            .frame(egui::Frame {
                fill: ui.style().visuals.panel_fill,
                ..Default::default()
            });

        if selection_history.stack.is_empty() || ctx.selection_state().selection_changed().is_some()
        {
            selection_history.update_selection(ctx.selection());
        }

        panel.show_collapsible(ui, expanded, |ui: &mut egui::Ui| {
            ui.name_panel("Selection panel");

            ui.panel_content(|ui| {
                let hover = "The selection view contains information and options about \
                    the currently selected object(s)";

                let selection = re_ui::PanelTitleBar::new("Selection")
                    .hover_text(hover)
                    .show_with_left_buttons(ui, |ui| {
                        // The history arrows sit closer together than egui's default spacing.
                        ui.spacing_mut().item_spacing.x = 2.0;
                        selection_history_ui(ctx, viewport, ui, selection_history)
                    });

                if let Some(selection) = selection {
                    ctx.command_sender()
                        .send_system(SystemCommand::set_selection(selection));
                }
            });

            // move the vertical spacing between the title and the content to _inside_ the scroll
            // area
            ui.add_space(-ui.spacing().item_spacing.y);

            let r = egui::ScrollArea::both()
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    ui.add_space(ui.spacing().item_spacing.y);
                    ui.panel_content(|ui| {
                        self.contents(ctx, viewport, view_states, ui);
                    });
                });
            r.state
        });

        // run modals (these are noop if the modals are not active)
        self.view_entity_modal.ui(ui.ctx(), ctx, viewport);
    }

    fn contents(
        &mut self,
        ctx: &ViewerContext<'_>,
        viewport: &ViewportBlueprint,
        view_states: &mut ViewStates,
        ui: &mut egui::Ui,
    ) {
        re_tracing::profile_function!();

        let selection = ctx.selection();

        if selection.is_empty() {
            return;
        }

        // no gap before the first item title
        ui.add_space(-ui.spacing().item_spacing.y);

        if selection.len() == 1 {
            for item in selection.iter_items() {
                let res = list_item::list_item_scope(ui, item, |ui| {
                    item_heading_with_breadcrumbs(ctx, viewport, ui, item);

                    self.item_ui(
                        ctx,
                        viewport,
                        view_states,
                        ui,
                        item,
                        UiLayout::SelectionPanel,
                    );
                });
                res.response.widget_info(|| {
                    egui::WidgetInfo::labeled(Role::Pane, true, "_selection_panel")
                });
            }
        } else {
            let response = list_item::list_item_scope(ui, "selections_panel", |ui| {
                ui.list_item().interactive(false).selected(true).show_flat(
                    ui,
                    list_item::LabelContent::new(format!(
                        "{} selected items",
                        re_format::format_uint(selection.len())
                    )),
                );

                for item in selection.iter_items() {
                    ui.add_space(4.0);
                    item_title_list_item(ctx, viewport, ui, item);
                }
            });
            response
                .response
                .widget_info(|| WidgetInfo::labeled(Role::Pane, true, "_selection_panel"));
        }
    }

    // TODO(emilk): this should probably be `impl DataUi for Item`
    fn item_ui(
        &mut self,
        ctx: &ViewerContext<'_>,
        viewport: &ViewportBlueprint,
        view_states: &mut ViewStates,
        ui: &mut egui::Ui,
        item: &Item,
        ui_layout: UiLayout,
    ) {
        re_tracing::profile_function!();

        match item {
            Item::ComponentPath(component_path) => {
                let ComponentPath {
                    entity_path,
                    component,
                } = component_path;

                let store_view_ctx = ctx.guess_store_view_context_for_entity(entity_path);
                let engine = store_view_ctx.db.storage_engine();
                let component_descriptor = engine
                    .schema()
                    .entity_component_descriptor(entity_path, *component)
                    .unwrap_or_else(|| ComponentDescriptor::partial(*component));

                let is_static = engine
                    .store()
                    .entity_has_static_component(entity_path, component_descriptor.component);

                ui.list_item_flat_noninteractive(
                    PropertyContent::new("Index type").value_text(if is_static {
                        "Static"
                    } else {
                        "Temporal"
                    }),
                );

                component_layers_ui(ui, store_view_ctx.db, entity_path, *component);

                let ComponentDescriptor {
                    archetype: archetype_name,
                    component,
                    component_type,
                } = component_descriptor;

                ui.list_item_flat_noninteractive(
                    PropertyContent::new("Component identifier").value_text(component.as_str()),
                );

                if let Some(archetype_name) = archetype_name {
                    name_property_with_hover_buttons(
                        ui,
                        "Archetype name",
                        archetype_name.full_name(),
                        archetype_name.doc_url(),
                    );
                }

                if let Some(component_type) = component_type {
                    name_property_with_hover_buttons(
                        ui,
                        "Component type",
                        component_type.full_name(),
                        component_type.doc_url(),
                    );
                }

                if let Some(datatype) = ctx.reflection().lookup_datatype(component) {
                    ui.list_item_flat_noninteractive(
                        PropertyContent::new("Arrow data type").value_text(format!("{datatype}")),
                    );
                }

                // Last, after all the properties of the component itself:
                list_existing_data_blueprints(ctx, viewport, ui, &entity_path.clone().into());
            }

            Item::InstancePath(instance_path) => {
                if instance_path.instance.is_specific() {
                    ui.list_item_flat_noninteractive(
                        PropertyContent::new("Instance")
                            .value_text(instance_path.instance.to_string()),
                    );
                }

                list_existing_data_blueprints(ctx, viewport, ui, instance_path);
            }

            Item::Container(container_id) => {
                container_top_level_properties(ctx, viewport, ui, container_id);
                container_children(ctx, viewport, ui, container_id);
            }

            Item::View(view_id) => {
                if let Some(view) = viewport.view(view_id) {
                    view_top_level_properties(ctx, ui, view);
                }
            }

            Item::DataResult(DataResultInteractionAddress {
                view_id,
                instance_path,
                visualizer: _,
            }) => {
                if instance_path.instance.is_specific() {
                    ui.list_item_flat_noninteractive(PropertyContent::new("Instance").value_fn(
                        |ui, _| {
                            let response = ui.button(instance_path.instance.to_string());
                            cursor_interact_with_selectable(
                                &ctx.app_ctx,
                                response,
                                Item::from(instance_path.clone()),
                            );
                        },
                    ));
                }

                if instance_path.is_all() {
                    let entity_path = &instance_path.entity_path;
                    let query_result = ctx.lookup_query_result(*view_id);
                    let data_result = query_result
                        .tree
                        .lookup_result_by_path(entity_path.hash())
                        .cloned();

                    if let Some(data_result) = &data_result
                        && let Some(view) = viewport.view(view_id)
                    {
                        let view_ctx = view.bundle_context_with_states(ctx, view_states);
                        let is_spatial_view =
                            view.class_identifier() == "3D" || view.class_identifier() == "2D";
                        if is_spatial_view {
                            coordinate_frame_ui(ui, &view_ctx, data_result);
                        }
                    }
                }
            }

            _ => {}
        }

        let store_view_ctx = if let Some(entity_path) = item.entity_path() {
            ctx.guess_store_view_context_for_entity(entity_path)
        } else {
            ctx.active_recording_store_view_context()
        };

        if let Some(data_ui_item) = data_section_ui(item) {
            ui.add_space(SPACE_BEFORE_FIRST_SECTION);
            ui.section_collapsing_header("Data").show(ui, |ui| {
                // TODO(#6075): Because `list_item_scope` changes it. Temporary until everything is `ListItem`.
                ui.spacing_mut().item_spacing.y = ui.global_style().spacing.item_spacing.y;
                data_ui_item.data_ui(&store_view_ctx, ui, ui_layout);
            });
        }

        match item {
            Item::StoreId(_) => {
                ui.section_collapsing_header("Properties").show(ui, |ui| {
                    show_recording_properties(&store_view_ctx, ui, ui_layout);
                });
            }

            Item::View(view_id) => {
                self.view_selection_ui(ctx, ui, viewport, view_id, view_states);
            }

            Item::DataResult(data_result) if data_result.instance_path.is_all() => {
                // NOTE: not implemented when a single instance is selected
                entity_selection_ui(
                    ctx,
                    ui,
                    &data_result.instance_path.entity_path,
                    viewport,
                    &data_result.view_id,
                    view_states,
                );
            }

            _ => {}
        }
    }

    fn view_selection_ui(
        &mut self,
        ctx: &ViewerContext<'_>,
        ui: &mut egui::Ui,
        viewport: &ViewportBlueprint,
        view_id: &ViewId,
        view_states: &mut ViewStates,
    ) {
        let markdown = r#"
# Entity path query syntax

Entity path queries are described as a list of include/exclude rules that act on paths:

```diff
+ /world/**           # add everything…
- /world/roads/**     # …but remove all roads…
+ /world/roads/main   # …but show main road
```

If there are multiple matching rules, the most specific rule wins.
If there are multiple rules of the same specificity, the last one wins.
If no rules match, the path is excluded.

The `/**` suffix matches the whole subtree, i.e. self and any child, recursively
(`/world/**` matches both `/world` and `/world/car/driver`).
Other uses of `*` are not (yet) supported.

`EntityPathFilter` sorts the rule by entity path, with recursive coming before non-recursive.
This means the last matching rule is also the most specific one.
For instance:

```diff
+ /world/**
- /world
- /world/car/**
+ /world/car/driver
```

The last rule matching `/world/car/driver` is `+ /world/car/driver`, so it is included.
The last rule matching `/world/car/hood` is `- /world/car/**`, so it is excluded.
The last rule matching `/world` is `- /world`, so it is excluded.
The last rule matching `/world/house` is `+ /world/**`, so it is included.
    "#
        .trim();

        clone_view_button_ui(ctx, ui, viewport, *view_id);

        if let Some(view) = viewport.view(view_id) {
            let view_class = view.class(ctx.view_class_registry());
            let view_state = view_states.get_mut_or_create(ctx.store_id(), view.id, view_class);

            let view_ctx = view.bundle_context_with_state(ctx, view_state);
            let selection = view_class.selection_ui(&view_ctx);
            {
                ui.add_space(SPACE_BEFORE_FIRST_SECTION);

                if selection.show_entity_filter {
                    let header = ui
                        .section_collapsing_header("Entity path filter")
                        .with_action_button(
                            &re_ui::icons::EDIT,
                            "Modify the entity query using the editor",
                            || {
                                self.view_entity_modal.open(*view_id);
                            },
                        )
                        .with_help_markdown(markdown);

                    header
                        .show(ui, |ui| {
                            // TODO(#6075): Because `list_item_scope` changes it. Temporary until everything is `ListItem`.
                            ui.spacing_mut().item_spacing.y =
                                ui.global_style().spacing.item_spacing.y;

                            if let Some(new_entity_path_filter) = entity_path_filter_ui(
                                ctx,
                                ui,
                                *view_id,
                                view.contents.entity_path_filter(),
                                &view.space_origin,
                            ) {
                                let path_subs = EntityPathSubs::new_with_origin(&view.space_origin);
                                let query_filter =
                                    new_entity_path_filter.resolve_forgiving(&path_subs);
                                view.contents.set_entity_path_filter(ctx, query_filter);
                            }
                        })
                        .header_response
                        .on_hover_text(
                            "The entity path query consists of a list of include/exclude rules \
                that determines what entities are part of this view",
                        );
                }
            }

            if let Some(section) = selection.visualizers {
                show_visualizers_section(ctx, ui, *view_id, section.add_options, &|ui| {
                    let view_ctx = view.bundle_context_with_state(ctx, view_state);
                    (section.ui)(ui, &view_ctx);
                });
            }

            for section in selection.extra_sections {
                ui.section_collapsing_header(section.title).show(ui, |ui| {
                    // TODO(#6075): Because `list_item_scope` changes it. Temporary until everything is `ListItem`.
                    ui.spacing_mut().item_spacing.y = ui.global_style().spacing.item_spacing.y;

                    let view_ctx = view.bundle_context_with_state(ctx, view_state);
                    (section.ui)(ui, &view_ctx);
                });
            }

            ui.section_collapsing_header("View properties")
                .show(ui, |ui| {
                    // TODO(#6075): Because `list_item_scope` changes it. Temporary until everything is `ListItem`.
                    ui.spacing_mut().item_spacing.y = ui.global_style().spacing.item_spacing.y;

                    let cursor = ui.cursor();

                    let view_ctx = view.bundle_context_with_state(ctx, view_state);
                    if let Some(blueprint_properties) = selection.blueprint_properties {
                        if let Err(err) = blueprint_properties(ui, &view_ctx) {
                            re_log::error_once!(
                                "Error in view selection UI (class: {}, display name: {}): {err}",
                                view.class_identifier(),
                                view_class.display_name(),
                            );
                        }
                    } else {
                        re_view::view_properties_ui(&view_ctx, ui);
                    }

                    if cursor == ui.cursor() {
                        ui.weak("(none)");
                    }
                });

            let view_ctx = view.bundle_context_with_state(ctx, view_state);

            view_components_defaults_section_ui(&view_ctx, ui, view);

            visible_time_range_ui_for_view(ctx, ui, view, view_class, view_state);
        }
    }
}

const VISUALIZERS_SECTION_HELP: &str = "# Visualizers

This section lists all active visualizers in this view.";

fn show_visualizers_section(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    view_id: ViewId,
    add_options: Vec<(EntityPath, RecommendedVisualizers)>,
    body: &dyn Fn(&mut egui::Ui),
) {
    ui.section_collapsing_header("Visualizers")
        .with_button(move |ui: &mut egui::Ui| {
            visualizer_section_plus_button(ctx, view_id, add_options, ui)
        })
        .with_help_markdown(VISUALIZERS_SECTION_HELP)
        .show(ui, |ui| {
            // TODO(#6075): Because `list_item_scope` changes it. Temporary until everything is `ListItem`.
            ui.spacing_mut().item_spacing.y = ui.global_style().spacing.item_spacing.y;

            body(ui);
        });
}

fn visualizer_section_plus_button(
    viewer_ctx: &ViewerContext<'_>,
    view_id: ViewId,
    add_options: Vec<(EntityPath, RecommendedVisualizers)>,
    ui: &mut egui::Ui,
) -> egui::Response {
    let query_result = viewer_ctx.lookup_query_result(view_id);
    let options = build_add_visualizer_menu_options(query_result, add_options);

    ui.spacing_mut().menu_margin = egui::Margin::same(0);
    ui.add(
        ui.small_icon_button_widget(&re_ui::icons::ADD, "Add new visualizer…")
            .enabled(!options.is_empty())
            .on_custom_menu(
                move |popup| popup.style(re_ui::menu::menu_style()),
                move |ui| {
                    menu_add_new_visualizer_for_view(viewer_ctx, view_id, options, ui);
                },
            )
            .on_hover_text("Add a new visualizer to the current view.")
            .on_disabled_hover_text("There are no visualizers available to add to this view."),
    )
}

/// Renders the popup menu listing entity+component options for adding new visualizers.
fn menu_add_new_visualizer_for_view(
    viewer_ctx: &ViewerContext<'_>,
    view_id: ViewId,
    options: Vec<AddVisualizerOption>,
    ui: &mut egui::Ui,
) {
    profile_function!();
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
    ui.spacing_mut().item_spacing.y = 0.0;

    let max_height = 0.85 * ui.content_rect().height();
    egui::ScrollArea::vertical()
        .max_height(max_height)
        .show(ui, |ui| {
            for option_per_entity in options {
                let entity_path = &option_per_entity.entity_path;

                ui.add(ComboItemHeader::new(
                    egui::RichText::new(entity_path.ui_string())
                        .color(ui.tokens().visualizer_list_path_text_color),
                ));

                for option in option_per_entity.options {
                    if ui
                        .add(
                            ComboItem::new(&option.display_name)
                                .selected(option.is_already_visualized),
                        )
                        .clicked()
                    {
                        add_new_visualizer(viewer_ctx, view_id, entity_path, option);
                        ui.close();
                    }
                }
            }
        });
}

/// List of options for adding a new visualizer from the "+" button menu for a given entity path.
struct AddVisualizerOption {
    pub entity_path: EntityPath,
    pub options: Vec<AddVisualizerOptionPerEntity>,
}

/// An option for adding a new visualizer.
struct AddVisualizerOptionPerEntity {
    pub view_system_id: ViewSystemIdentifier,
    pub recommended_mappings: re_viewer_context::RecommendedMappings,
    pub display_name: String,
    pub is_already_visualized: bool,
}

/// Converts per-entity [`RecommendedVisualizers`] into the flat menu options used by the "+" button.
fn build_add_visualizer_menu_options(
    query_result: &DataQueryResult,
    add_options: Vec<(EntityPath, RecommendedVisualizers)>,
) -> Vec<AddVisualizerOption> {
    profile_function!();

    let mut result: Vec<AddVisualizerOption> = vec![];
    for (entity_path, recommended_visualizers) in add_options {
        let data_result = query_result.tree.lookup_result_by_path(entity_path.hash());
        let Some(data_result) = data_result else {
            continue;
        };

        let options =
            collect_add_visualizer_options_for_entity(data_result, &recommended_visualizers);
        if !options.is_empty() {
            result.push(AddVisualizerOption {
                entity_path,
                options,
            });
        }
    }

    result
}

fn collect_add_visualizer_options_for_entity(
    data_result: &DataResult,
    recommended_visualizers: &RecommendedVisualizers,
) -> Vec<AddVisualizerOptionPerEntity> {
    let existing_visualizers = &data_result.visualizer_instructions;

    let mut visualizer_options = vec![];
    for (view_system_id, recommended_mappings_per_view_system) in
        recommended_visualizers.all_recommendations()
    {
        for recommended_mappings in recommended_mappings_per_view_system {
            let Some(display_name) = recommended_mappings.display_name() else {
                continue;
            };

            // Check if there is already a visualizer that covers this recommendation.
            let is_already_visualized = existing_visualizers.iter().any(|visualizer| {
                visualizer.visualizer_type == *view_system_id
                    && recommended_mappings.is_covered_by(&visualizer.component_mappings)
            });

            visualizer_options.push(AddVisualizerOptionPerEntity {
                view_system_id: *view_system_id,
                recommended_mappings: recommended_mappings.clone(),
                display_name,
                is_already_visualized,
            });
        }
    }

    visualizer_options
}

/// Adds the selected option as a new visualizer
fn add_new_visualizer(
    viewer_ctx: &ViewerContext<'_>,
    view_id: ViewId,
    entity_path: &EntityPath,
    option: AddVisualizerOptionPerEntity,
) {
    use re_sdk_types::Archetype as _;
    use re_sdk_types::blueprint::archetypes::{ActiveVisualizers, ViewContents};

    // Compute override base path for this entity in the current view.
    let override_base_path =
        ViewContents::blueprint_base_visualizer_path_for_entity(view_id.uuid(), entity_path);

    // Get existing active visualizer instructions for this entity (if any).
    let query_result = viewer_ctx.lookup_query_result(view_id);
    let existing_instructions: Vec<VisualizerInstruction> = query_result
        .tree
        .lookup_result_by_path(entity_path.hash())
        .map(|data_result| data_result.visualizer_instructions.clone())
        .unwrap_or_default();

    // Create the new instruction.
    let new_instruction = option.recommended_mappings.into_visualizer_instruction(
        VisualizerInstructionId::new_random(),
        option.view_system_id,
        &override_base_path,
    );

    // Build the updated list of active visualizer IDs.
    let active_visualizer_archetype = ActiveVisualizers::new(
        std::iter::chain(
            existing_instructions.iter().map(|v| &v.id),
            std::iter::once(&new_instruction.id),
        )
        .map(|v| v.0),
    );

    // If this is the first time we persist ActiveVisualizers for this entity,
    // we must also write out all previously-heuristic instructions.
    let did_not_yet_persist = viewer_ctx
        .blueprint_db()
        .latest_at(
            viewer_ctx.blueprint_query,
            &override_base_path,
            ActiveVisualizers::all_components()
                .iter()
                .map(|c| c.component),
        )
        .components
        .is_empty();
    if did_not_yet_persist {
        for instruction in &existing_instructions {
            instruction.write_instruction_to_blueprint(viewer_ctx);
        }
    }

    viewer_ctx.save_blueprint_archetype(override_base_path, &active_visualizer_archetype);
    new_instruction.write_instruction_to_blueprint(viewer_ctx);
}

/// Shows the active coordinate frame if it isn't the fallback frame.
///
/// This is not technically a visualizer, but it affects visualization, so we show it alongside.
fn coordinate_frame_ui(ui: &mut egui::Ui, ctx: &ViewContext<'_>, data_result: &DataResult) {
    use re_sdk_types::archetypes;
    use re_view::latest_at_with_blueprint_resolved_data;

    let component_descr = archetypes::CoordinateFrame::descriptor_frame();
    let component = component_descr.component;
    let query_result = latest_at_with_blueprint_resolved_data(
        ctx,
        &ctx.current_query(),
        data_result,
        [component],
        None, // coordinate frames aren't associated with any particular visualizer
    );

    let Some(frame_id_before) = query_result
        .get_mono::<TransformFrameId>(component)
        .map(|f| f.to_string())
    else {
        return;
    };

    let mut frame_id = frame_id_before.clone();
    let property_content = list_item::PropertyContent::new("Coordinate frame")
        .value_fn(|ui, _| {
            // Show matching, non-entity-path-derived frame IDs as suggestions when the user edits the frame name.
            let suggestions = {
                let caches = ctx.viewer_ctx.store_context.caches;
                let frame_id_registry =
                    caches.memoizer(|c: &mut re_viewer_context::TransformDatabaseStoreCache| {
                        c.frame_id_registry(ctx.viewer_ctx.recording())
                    });

                frame_id_registry
                    .iter_frame_ids()
                    .filter(|(_, id)| !id.is_entity_path_derived())
                    .map(|(_, id)| id.to_string())
                    .collect::<Vec<String>>()
            };
            autocomplete_text_edit(
                ui,
                &mut frame_id,
                &suggestions,
                Some(&frame_id_before),
                None::<&str>,
            );
        })
        .with_menu_button(&re_ui::icons::MORE, "More options", |ui: &mut egui::Ui| {
            reset_override_button(
                ctx.viewer_ctx,
                ui,
                component_descr.clone(),
                data_result.override_base_path(),
            );
        });

    ui.list_item_flat_noninteractive(property_content)
        .on_hover_ui(|ui| {
            ui.markdown_ui(
                "The coordinate frame this entity is associated with.

To learn more about coordinate frames, see the [Spaces & Transforms](https://rerun.com/docs/data-model/transforms) in the manual.",
            );
        });

    if frame_id_before.is_empty() {
        ui.warning_label(format!(
            "CoordinateFrame has an empty frame ID; falling back to the implicit frame {}.",
            TransformFrameId::from_entity_path(&data_result.entity_path).as_str(),
        ));
    }

    if frame_id_before != frame_id {
        // Save as blueprint override.
        ctx.save_blueprint_component(
            data_result.override_base_path().clone(),
            &component_descr,
            &TransformFrameId::new(&frame_id),
        );
    }
}

pub fn reset_override_button(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    component_descr: ComponentDescriptor,
    override_path: &EntityPath,
) {
    let component = component_descr.component;
    let raw_override = ctx.raw_latest_at_in_current_blueprint(override_path, component);
    let raw_override_default_blueprint =
        ctx.raw_latest_at_in_default_blueprint(override_path, component);

    if ui
        .add_enabled(
            raw_override != raw_override_default_blueprint,
            egui::Button::new("Reset override to default blueprint"),
        )
        .on_hover_text("Resets the override to what is specified in the default blueprint")
        .on_disabled_hover_text("Current override is the same as the override specified in the default blueprint (if any)")
        .clicked()
    {
        ctx.reset_blueprint_component(override_path.clone(), component_descr);
        ui.close();
    }
}

fn show_recording_properties(
    store_view_ctx: &StoreViewContext<'_>,
    ui: &mut egui::Ui,
    ui_layout: UiLayout,
) {
    re_tracing::profile_function!();

    let mut property_entities = store_view_ctx
        .db
        .sorted_entity_paths()
        .filter_map(|entity_path| entity_path.strip_prefix(&EntityPath::properties()))
        .collect::<Vec<_>>();
    property_entities.sort();

    if property_entities.is_empty() {
        ui.label("No properties found for this recording.");
    } else {
        list_item::list_item_scope(ui, "recording_properties", |ui| {
            for suffix_path in property_entities {
                let entity_path = EntityPath::properties() / suffix_path.clone();
                if suffix_path.is_root() {
                    // No header - this is likely `RecordingInfo`.
                } else if suffix_path.len() == 1 {
                    // Single nested - this is what we expect in the normal case.
                    ui.add_space(8.0);
                    ui.label(re_case::to_human_case_digits_as_letters(
                        suffix_path[0].unescaped_str(),
                    ))
                    .on_hover_ui(|ui| {
                        ui.label(entity_path.syntax_highlighted(ui.style()));
                    });
                } else {
                    // Deeply nested - show the full path.
                    ui.add_space(8.0);
                    ui.label(suffix_path.to_string()).on_hover_ui(|ui| {
                        ui.label(entity_path.syntax_highlighted(ui.style()));
                    });
                }
                entity_path.data_ui(store_view_ctx, ui, ui_layout);
            }
        });
    }
}

fn entity_selection_ui(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    entity_path: &EntityPath,
    viewport: &ViewportBlueprint,
    view_id: &ViewId,
    view_states: &mut ViewStates,
) {
    let query_result = ctx.lookup_query_result(*view_id);
    let data_result = query_result
        .tree
        .lookup_result_by_path(entity_path.hash())
        .cloned();

    if let Some(view) = viewport.view(view_id) {
        let class = view.class(ctx.view_class_registry());
        let store_id = ctx.store_id();
        view_states.ensure_state_exists(store_id, *view_id, class);
        let view_state = view_states
            .get(store_id, *view_id, class)
            .expect("State got created just now"); // Convince borrow checker we're not mutating `view_states` anymore.
        let view_ctx = view.bundle_context_with_state(ctx, view_state);

        let empty_errors = VisualizerViewReport::default();
        let visualizer_errors = view_states
            .per_visualizer_type_reports(store_id, *view_id)
            .unwrap_or(&empty_errors);

        visualizer_ui(&view_ctx, view, visualizer_errors, entity_path, ui);
    }

    if let Some(data_result) = &data_result {
        visible_time_range_ui_for_data_result(ctx, ui, data_result);
    }
}

fn clone_view_button_ui(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    viewport: &ViewportBlueprint,
    view_id: ViewId,
) {
    ui.list_item_flat_noninteractive(
        list_item::ButtonContent::new("Clone this view")
            .on_click(|| {
                if let Some(new_view_id) = viewport.duplicate_view(&view_id, ctx) {
                    ctx.command_sender()
                        .send_system(SystemCommand::set_selection(Item::View(new_view_id)));
                    viewport.mark_user_interaction(ctx);
                }
            })
            .hover_text("Create an exact duplicate of this view including all blueprint settings"),
    );
}

/// Returns a new filter when the editing is done, and there has been a change.
fn entity_path_filter_ui(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    view_id: ViewId,
    filter: &ResolvedEntityPathFilter,
    origin: &EntityPath,
) -> Option<EntityPathFilter> {
    fn syntax_highlight_entity_path_filter(
        tokens: &re_ui::DesignTokens,
        style: &egui::Style,
        mut string: &str,
    ) -> egui::text::LayoutJob {
        let font_id = egui::TextStyle::Body.resolve(style);

        let mut job = egui::text::LayoutJob::default();

        while !string.is_empty() {
            let newline = string.find('\n').unwrap_or(string.len() - 1);
            let line = &string[..=newline];
            string = &string[newline + 1..];
            let is_exclusion = line.trim_start().starts_with('-');

            let color = if is_exclusion {
                tokens.text_subdued
            } else {
                tokens.info_log_text_color
            };

            let text_format = egui::TextFormat {
                font_id: font_id.clone(),
                color,
                ..Default::default()
            };

            job.append(line, 0.0, text_format);
        }

        job
    }

    fn text_layouter(
        ui: &egui::Ui,
        text: &dyn TextBuffer,
        wrap_width: f32,
    ) -> std::sync::Arc<egui::Galley> {
        let mut layout_job =
            syntax_highlight_entity_path_filter(ui.tokens(), ui.style(), text.as_str());
        layout_job.wrap.max_width = wrap_width;
        ui.fonts_mut(|f| f.layout_job(layout_job))
    }

    // We store the string we are temporarily editing in the `Ui`'s temporary data storage.
    // This is so it can contain invalid rules while the user edits it, and it's only normalized
    // when they press enter, or stops editing.
    let filter_text_id = ui.make_persistent_id("filter_text");

    let mut filter_string = ui.data_mut(|data| {
        data.get_temp_mut_or_insert_with::<String>(filter_text_id, || {
            // We hide the properties filter by default.
            filter.formatted_without_properties()
        })
        .clone()
    });

    let response = ui
        .add(
            egui::TextEdit::multiline(&mut filter_string)
                .desired_width(ui.spacing().text_edit_width.at_least(ui.available_width()))
                .layouter(&mut text_layouter),
        )
        .accessible_name("Entity path filter");

    if response.has_focus() {
        ui.data_mut(|data| data.insert_temp::<String>(filter_text_id, filter_string.clone()));
    } else {
        // Reconstruct it from the filter next frame
        ui.data_mut(|data| data.remove::<String>(filter_text_id));
    }

    // Show some statistics about the query, print a warning text if something seems off.
    let query = ctx.lookup_query_result(view_id);
    if query.num_matching_entities == 0 {
        ui.warning_label("Does not match any entity");
    } else if query.num_matching_entities == 1 {
        ui.label("Matches 1 entity");
    } else {
        ui.label(format!("Matches {} entities", query.num_matching_entities));
    }
    if query.num_matching_entities != 0 && query.num_visualized_entities == 0 {
        // TODO(andreas): Talk about this root bit only if it's a spatial view.
        // NOLINT: `EntityPath`'s debug impl doesn't quote the result.
        ui.warning_label(
            format!("This view is not able to visualize any of the matched entities using the current root \"{origin:?}\"."), // NOLINT
        );
    }

    // Apply the edit.
    let new_filter = EntityPathFilter::parse_forgiving(&filter_string);
    if response.changed() && new_filter != filter.unresolved() {
        Some(new_filter)
    } else {
        None // no change
    }
}

fn container_children(
    ctx: &ViewerContext<'_>,
    viewport: &ViewportBlueprint,
    ui: &mut egui::Ui,
    container_id: &ContainerId,
) {
    let Some(container) = viewport.container(container_id) else {
        return;
    };

    let container_visible =
        is_contents_and_ancestors_visible(viewport, &Contents::Container(*container_id));

    let show_content = |ui: &mut egui::Ui| {
        let mut has_child = false;
        for child_contents in &container.contents {
            has_child |= show_list_item_for_container_child(
                ctx,
                viewport,
                ui,
                child_contents,
                container_visible,
            );
        }

        if !has_child {
            ui.list_item_flat_noninteractive(
                list_item::LabelContent::new("empty — use the + button to add content").weak(true),
            );
        }
    };

    ui.add_space(SPACE_BEFORE_FIRST_SECTION);
    ui.section_collapsing_header("Contents")
        .with_action_button(
            &re_ui::icons::ADD,
            "Add a new view or container to this container",
            || {
                show_add_view_or_container_modal(*container_id);
            },
        )
        .show(ui, show_content);
}

/// Whether the contents and all of its ancestor containers are visible.
///
/// This is the same rule the blueprint tree uses to show contents as hidden.
fn is_contents_and_ancestors_visible(viewport: &ViewportBlueprint, contents: &Contents) -> bool {
    let mut contents = *contents;
    loop {
        if !viewport.is_contents_visible(&contents) {
            return false;
        }
        match viewport.parent(&contents) {
            Some(parent) => contents = Contents::Container(parent),
            None => return true,
        }
    }
}

fn data_section_ui(item: &Item) -> Option<Box<dyn DataUi>> {
    match item {
        Item::AppId(app_id) => Some(Box::new(app_id.clone())),
        Item::DataSource(data_source) => Some(Box::new(data_source.clone())),
        Item::StoreId(store_id) => Some(Box::new(store_id.clone())),
        Item::ComponentPath(component_path) => Some(Box::new(component_path.clone())),
        Item::InstancePath(instance_path) => Some(Box::new(instance_path.clone())),
        Item::DataResult(data_result) => Some(Box::new(data_result.instance_path.clone())),
        // Skip data ui since we don't know yet what to show for these.
        Item::TableId(_)
        | Item::View(_)
        | Item::Container(_)
        | Item::RedapEntry { .. }
        | Item::RedapServer(_) => None,
    }
}

/// A property row showing a (fully qualified) name as a plain label, with icon
/// buttons that appear right after the end of the label when the row is hovered:
/// one to copy the name, and — when the name has a documentation page — one to
/// open it.
///
/// When the label is too long it truncates to make room, so the buttons stay
/// at the end of the row.
/// Where the chunks of a component come from.
enum ComponentSource<'a> {
    /// A layer of the segment itself.
    Layer(&'a re_types_core::LayerName),

    /// An asset, with its layers that hold the component.
    Asset {
        asset_id: &'a re_types_core::SegmentId,
        layers: Vec<&'a re_types_core::LayerName>,
    },
}

impl ComponentSource<'_> {
    fn name(&self) -> &str {
        match self {
            Self::Layer(layer) => layer.as_str(),
            Self::Asset { asset_id, .. } => asset_id.as_str(),
        }
    }
}

/// The layers a component comes from, with the layers of each asset grouped under the asset.
///
/// Shows nothing for a recording without layers.
fn component_layers_ui(
    ui: &mut egui::Ui,
    db: &re_entity_db::EntityDb,
    entity_path: &EntityPath,
    component: re_types_core::ComponentIdentifier,
) {
    let Some(manifest) = db.rrd_manifest_index().manifest() else {
        return;
    };

    // The recording id of a dataset segment is its segment id.
    let own_segment_id = db.store_id().recording_id().as_str();

    // Sorted by segment id, so the layers of one asset come one after another.
    let mut sources: Vec<ComponentSource<'_>> = manifest
        .layers_of_component(entity_path, component)
        .iter()
        .chunk_by(|segment_layer| &segment_layer.segment_id)
        .into_iter()
        .flat_map(|(segment_id, segment_layers)| {
            let layers = segment_layers.map(|segment_layer| &segment_layer.layer);
            if segment_id.as_str() == own_segment_id {
                layers.map(ComponentSource::Layer).collect_vec()
            } else {
                vec![ComponentSource::Asset {
                    asset_id: segment_id,
                    layers: layers.collect(),
                }]
            }
        })
        .collect();
    if sources.is_empty() {
        return;
    }
    sources.sort_by_key(|source| matches!(source, ComponentSource::Layer(_)));

    property_with_hover_buttons(
        ui,
        "Layer",
        &sources.iter().map(ComponentSource::name).join(", "),
        Some("https://rerun.com/docs/manage/layers".to_owned()),
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (i, source) in sources.iter().enumerate() {
                    if 0 < i {
                        ui.label(", ");
                    }
                    match source {
                        ComponentSource::Layer(layer) => {
                            ui.label(layer.as_str());
                        }
                        ComponentSource::Asset { asset_id, layers } => {
                            let response = ui
                                .horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x =
                                        ui.tokens().text_to_icon_padding();
                                    ui.small_icon(&icons::ASSET, None);
                                    ui.label(asset_id.as_str());
                                })
                                .response;
                            response.on_hover_text(format!(
                                "{}: {}",
                                re_format::format_plural_s(layers.len(), "layer"),
                                layers.iter().map(|layer| layer.as_str()).join(", ")
                            ));
                        }
                    }
                }
            });
        },
    );
}

fn name_property_with_hover_buttons(
    ui: &mut egui::Ui,
    property_label: &str,
    full_name: &str,
    doc_url: Option<String>,
) {
    property_with_hover_buttons(ui, property_label, full_name, doc_url, |ui| {
        // Same as `PropertyContent::value_text`.
        ui.add(egui::Label::new(full_name).truncate());
    });
}

/// A property row whose value shows a copy button, and a documentation button for a `doc_url`,
/// while the row is hovered.
///
/// The copy button copies `copy_text`.
fn property_with_hover_buttons(
    ui: &mut egui::Ui,
    property_label: &str,
    copy_text: &str,
    doc_url: Option<String>,
    value_ui: impl Fn(&mut egui::Ui),
) {
    ui.list_item_flat_noninteractive(PropertyContent::new(property_label).value_fn(
        move |ui, _| {
            // The row is non-interactive, so compute its hover state ourselves, the
            // same way list-item buttons do (see `ItemButtons::should_show_buttons`).
            let row_rect = egui::Rect::from_x_y_ranges(ui.full_span(), ui.max_rect().y_range());
            let row_hovered = ui.ctx().rect_contains_pointer(ui.layer_id(), row_rect)
                && !egui::DragAndDrop::has_any_payload(ui.ctx())
                && ui.ctx().dragged_id().is_none();

            if !row_hovered {
                value_ui(ui);
                return;
            }

            // Reserve room for the icon buttons, so a long label truncates instead
            // of pushing them out of the row.
            let button_count = if doc_url.is_some() { 2.0 } else { 1.0 };
            let button_width = re_ui::Size::inherited(ui).icon_button_size().x;
            let reserved = button_count * (button_width + ui.spacing().item_spacing.x);
            let label_budget = (ui.available_width() - reserved).max(0.0);

            ui.scope(|ui| {
                ui.set_max_width(label_budget);
                value_ui(ui);
            });

            if ui
                .small_icon_button(&re_ui::icons::COPY, "Copy")
                .on_hover_text("Copy")
                .clicked()
            {
                ui.copy_text(copy_text.to_owned());
                // Shows up as a notification toast, so the user knows the click landed.
                re_log::info!("Copied {copy_text:?} to clipboard");
            }

            if let Some(doc_url) = &doc_url
                && ui
                    .small_icon_button(&re_ui::icons::EXTERNAL_LINK, "Read documentation")
                    .on_hover_text("Read documentation")
                    .clicked()
            {
                ui.open_url(egui::OpenUrl::new_tab(doc_url));
            }
        },
    ));
}

/// Display a list of all the views an entity appears in.
fn list_existing_data_blueprints(
    ctx: &ViewerContext<'_>,
    viewport: &ViewportBlueprint,
    ui: &mut egui::Ui,
    instance_path: &InstancePath,
) {
    let views_with_path =
        viewport.views_containing_entity_path(ctx, instance_path.entity_path.hash());

    let store_view_ctx = ctx.guess_store_view_context_for_entity(&instance_path.entity_path);

    if views_with_path.is_empty() {
        ui.weak("(Not shown in any view)");
    } else {
        for &view_id in &views_with_path {
            if let Some(view) = viewport.view(&view_id) {
                let view_name = view.display_name_or_default();
                let class = view.class(ctx.view_class_registry());

                let item = Item::DataResult(DataResultInteractionAddress {
                    view_id,
                    instance_path: instance_path.clone(),
                    visualizer: None,
                });
                let is_selected = ctx.selection().contains_item(&item);

                let item_for_label = item.clone();
                let response = ui.list_item().selected(is_selected).show_flat(
                    ui,
                    PropertyContent::new("Shown in").value_fn(|ui, _| {
                        let label_response = ui
                            .selectable_label_with_icon(
                                class.icon(),
                                view_name.as_ref(),
                                is_selected,
                            )
                            .on_hover_text(format!("{} view", class.display_name()));

                        cursor_interact_with_selectable(
                            &ctx.app_ctx,
                            label_response,
                            item_for_label,
                        );
                    }),
                );

                let response = response.on_hover_ui(|ui| {
                    let include_subtree = false;
                    item_ui::instance_hover_card_ui(
                        ui,
                        &store_view_ctx,
                        instance_path,
                        include_subtree,
                    );
                });

                // We don't use item_ui::cursor_interact_with_selectable here because the forced
                // hover background is distracting and not useful.
                ctx.handle_select_hover_drag_interactions(&response, item, false);
            }
        }
    }
}

/// Display the top-level properties of a view.
///
/// This includes the name, space origin entity, and view type. These properties are singled
/// out as needing to be edited in most case when creating a new view, which is why they are
/// shown at the very top.
fn view_top_level_properties(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    view: &re_viewport_blueprint::ViewBlueprint,
) {
    ui.list_item_flat_noninteractive(PropertyContent::new("Name").value_fn(|ui, _| {
        ui.spacing_mut().text_edit_width = ui
            .spacing_mut()
            .text_edit_width
            .at_least(ui.available_width());

        let mut name = view.display_name.clone().unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut name).hint_text("(default)"));
        view.set_display_name(ctx, if name.is_empty() { None } else { Some(name) });
    }));

    ui.list_item_flat_noninteractive(PropertyContent::new("Space origin").value_fn(|ui, _| {
        ui.spacing_mut().text_edit_width = ui
            .spacing_mut()
            .text_edit_width
            .at_least(ui.available_width());

        super::view_space_origin_ui::view_space_origin_widget_ui(ui, ctx, view);
    }))
    .on_hover_text(
        "The entity used for $origin in this view's entity path filter. \
         For spatial views, it also defines the default for the coordinate system in which data is displayed.",
    );

    ui.list_item_flat_noninteractive(
        PropertyContent::new("View type")
            .value_text(view.class(ctx.view_class_registry()).display_name()),
    )
    .on_hover_text("The type of this view");
}

fn container_top_level_properties(
    ctx: &ViewerContext<'_>,
    viewport: &ViewportBlueprint,
    ui: &mut egui::Ui,
    container_id: &ContainerId,
) {
    let Some(container) = viewport.container(container_id) else {
        return;
    };

    ui.list_item_flat_noninteractive(PropertyContent::new("Name").value_fn(|ui, _| {
        ui.spacing_mut().text_edit_width = ui
            .spacing_mut()
            .text_edit_width
            .at_least(ui.available_width());

        let mut name = container.display_name.clone().unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut name));
        container.set_display_name(ctx, if name.is_empty() { None } else { Some(name) });
    }));

    let parent_kind = viewport
        .parent(&Contents::Container(*container_id))
        .and_then(|parent_id| viewport.container(&parent_id))
        .map(|parent| parent.container_kind);

    ui.list_item_flat_noninteractive(PropertyContent::new("Container kind").value_fn(|ui, _| {
        let mut container_kind = container.container_kind;
        container_kind_selection_ui(ui, &mut container_kind, parent_kind);
        viewport.set_container_kind(*container_id, container_kind);
    }));

    if container.container_kind == ContainerKind::Grid {
        ui.list_item_flat_noninteractive(PropertyContent::new("Columns").value_fn(|ui, _| {
            fn columns_to_string(columns: Option<u32>) -> String {
                match columns {
                    None => "Auto".to_owned(),
                    Some(cols) => cols.to_string(),
                }
            }

            let mut new_columns = container.grid_columns;

            egui::ComboBox::from_id_salt("container_grid_columns")
                .selected_text(columns_to_string(new_columns))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut new_columns, None, columns_to_string(None));

                    ui.separator();

                    for columns in 1..=container.contents.len() as u32 {
                        ui.selectable_value(
                            &mut new_columns,
                            Some(columns),
                            columns_to_string(Some(columns)),
                        );
                    }
                });

            container.set_grid_columns(ctx, new_columns);
        }));
    }

    ui.list_item_flat_noninteractive(
        list_item::ButtonContent::new("Simplify hierarchy")
            .on_click(|| {
                viewport.simplify_container(
                    container_id,
                    egui_tiles::SimplificationOptions {
                        prune_empty_tabs: true,
                        prune_empty_containers: true,
                        prune_single_child_tabs: false,
                        prune_single_child_containers: false,
                        all_panes_must_have_tabs: true,
                        join_nested_linear_containers: true,
                        flatten_tabs_in_tabs: false,
                    },
                );
            })
            .hover_text("Simplify this container and its children"),
    );

    fn equal_shares(shares: &[f32]) -> bool {
        shares.iter().all(|&share| share == shares[0])
    }

    let all_shares_are_equal =
        equal_shares(&container.col_shares) && equal_shares(&container.row_shares);

    if container.contents.len() > 1
        && match container.container_kind {
            ContainerKind::Tabs => false,
            ContainerKind::Horizontal | ContainerKind::Vertical | ContainerKind::Grid => true,
        }
    {
        ui.list_item_flat_noninteractive(
            list_item::ButtonContent::new("Distribute content equally")
                .on_click(|| {
                    viewport.make_all_children_same_size(container_id);
                })
                .enabled(!all_shares_are_equal)
                .hover_text("Make all children the same size"),
        );
    }
}

/// Drop-down for picking a container kind.
///
/// A linear kind equal to `parent_kind` is disabled, because simplifying the tree would merge
/// the container into its parent. `parent_kind` is `None` for the root container.
fn container_kind_selection_ui(
    ui: &mut egui::Ui,
    in_out_kind: &mut ContainerKind,
    parent_kind: Option<ContainerKind>,
) {
    let selected_text = format!("{in_out_kind:?}");

    ui.drop_down_menu("container_kind", selected_text, |ui| {
        static_assertions::const_assert_eq!(ContainerKind::ALL.len(), 4);
        for (kind, icon) in [
            (ContainerKind::Tabs, &icons::CONTAINER_TABS),
            (ContainerKind::Grid, &icons::CONTAINER_GRID),
            (ContainerKind::Horizontal, &icons::CONTAINER_HORIZONTAL),
            (ContainerKind::Vertical, &icons::CONTAINER_VERTICAL),
        ] {
            let enabled = match kind {
                ContainerKind::Tabs | ContainerKind::Grid => true,
                ContainerKind::Horizontal | ContainerKind::Vertical => Some(kind) != parent_kind,
            };

            let response = ui
                .add_enabled_ui(enabled, |ui| {
                    ui.list_item().selected(*in_out_kind == kind).show_flat(
                        ui,
                        list_item::LabelContent::new(format!("{kind:?}")).with_icon(icon),
                    )
                })
                .inner
                .on_disabled_hover_text(
                    "The parent container has the same kind, so this container would be merged into it",
                );

            if response.clicked() {
                *in_out_kind = kind;
            }
        }
    })
    .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, "Container kind"));
}

// TODO(#4560): this code should be generic and part of re_data_ui
/// Show a list item for a single container child.
///
/// The child is shown as hidden if it, or any container above it, is hidden.
///
/// Return true if successful.
fn show_list_item_for_container_child(
    ctx: &ViewerContext<'_>,
    viewport: &ViewportBlueprint,
    ui: &mut egui::Ui,
    child_contents: &Contents,
    parent_visible: bool,
) -> bool {
    let mut remove_contents = false;
    let (item, list_item_content) = match child_contents {
        Contents::View(view_id) => {
            let Some(view) = viewport.view(view_id) else {
                re_log::warn_once!("Could not find view with ID {view_id:?}",);
                return false;
            };

            let view_name = view.display_name_or_default();
            (
                Item::View(*view_id),
                list_item::LabelContent::new(view_name.as_ref())
                    .with_icon(view.class(ctx.view_class_registry()).icon())
                    .subdued(!(parent_visible && view.visible))
                    .with_buttons(|ui| {
                        let response = ui
                            .small_icon_button(&icons::REMOVE, "Remove this view")
                            .on_hover_text("Remove this view");

                        if response.clicked() {
                            remove_contents = true;
                        }
                    }),
            )
        }
        Contents::Container(container_id) => {
            let Some(container) = viewport.container(container_id) else {
                re_log::warn_once!("Could not find container with ID {container_id:?}",);
                return false;
            };

            let container_name = container.display_name_or_default();

            (
                Item::Container(*container_id),
                list_item::LabelContent::new(container_name.as_ref())
                    .with_icon(icon_for_container_kind(&container.container_kind))
                    .subdued(!(parent_visible && container.visible))
                    .with_buttons(|ui| {
                        let response = ui
                            .small_icon_button(&icons::REMOVE, "Remove this container")
                            .on_hover_text("Remove this container");

                        if response.clicked() {
                            remove_contents = true;
                        }
                    }),
            )
        }
    };

    let is_item_hovered =
        ctx.selection_state().highlight_for_ui_element(&item) == HoverHighlight::Hovered;

    let response = ui
        .list_item()
        .force_hovered(is_item_hovered)
        .show_flat(ui, list_item_content);

    context_menu_ui_for_item(
        ctx,
        viewport,
        &item,
        &response,
        SelectionUpdateBehavior::Ignore,
    );
    ctx.handle_select_hover_drag_interactions(&response, item, false);

    if remove_contents {
        viewport.mark_user_interaction(ctx);
        viewport.remove_contents(*child_contents);
    }

    true
}

#[cfg(test)]
mod tests {
    use re_chunk::{LatestAtQuery, RowId, TimePoint, Timeline};
    use re_log_types::TimeType;
    use re_log_types::example_components::{MyPoint, MyPoints};
    use re_sdk_types::archetypes;
    use re_sdk_types::blueprint::archetypes as blueprint_archetypes;
    use re_test_context::TestContext;
    use re_test_context::external::egui_kittest;
    use re_test_context::external::egui_kittest::kittest::{NodeT as _, Queryable as _};
    use re_test_viewport::{TestContextExt as _, TestView};
    use re_types_core::{LayerName, SegmentId};
    use re_viewer_context::{
        RecommendedView, TimeControlCommand, ViewClass as _, blueprint_timeline,
    };
    use re_viewport_blueprint::{ContainerBlueprint, ViewBlueprint};

    use super::*;

    fn get_test_context() -> TestContext {
        let mut test_context = TestContext::new_with_store_info(
            re_log_msg::StoreInfo::testing_with_recording_id("test_recording"),
        );
        test_context.component_ui_registry = re_component_ui::create_component_ui_registry();
        re_data_ui::register_component_uis(&mut test_context.component_ui_registry);
        test_context
    }

    fn selection_panel_ui(
        test_context: &TestContext,
        viewport_blueprint: &ViewportBlueprint,
        ui: &mut egui::Ui,
    ) {
        test_context.run(&ui.ctx().clone(), |viewer_ctx| {
            ui.scope_builder(
                // We need this to for `re_ui::is_in_resizable_container` to return the correct thing…
                egui::UiBuilder::new()
                    .ui_stack_info(egui::UiStackInfo::new(egui::UiKind::RightPanel)),
                |ui| {
                    egui::Frame::new().inner_margin(8.0).show(ui, |ui| {
                        SelectionPanel::default().contents(
                            viewer_ctx,
                            viewport_blueprint,
                            &mut ViewStates::default(),
                            ui,
                        );
                    });
                },
            );
        });

        test_context.handle_system_commands(ui.ctx());
    }

    /// Snapshot test for the selection panel when a recording is selected.
    #[test]
    fn selection_panel_recording_snapshot() {
        let mut test_context = get_test_context();

        // Select recording:
        let recording_id = test_context.active_store_id();
        test_context
            .selection_state
            .lock()
            .set_selection(Item::StoreId(recording_id));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([600.0, 400.0])
            .build_ui(move |ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();

        {
            // Redact size estimation, since small changes to our code can change it slightly:
            let mut recording_size_label = harness
                .get_all_by_label_contains(" KiB")
                .next()
                .unwrap()
                .rect();
            recording_size_label.set_width(80.0); // Compensate for different number of digits
            harness.mask(recording_size_label);
        }

        harness.snapshot("selection_panel_recording");
    }

    /// Snapshot test for the selection panel when a recording is selected
    /// and hovering on app id.
    #[test]
    fn selection_panel_recording_hover_app_id_snapshot() {
        let mut test_context = get_test_context();

        // Select recording:
        let recording_id = test_context.active_store_id();
        test_context
            .selection_state
            .lock()
            .set_selection(Item::StoreId(recording_id));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([600.0, 400.0])
            // With the tooltip, the panel takes more frames to settle than the default step limit.
            .with_max_steps(10)
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.get_by_label("test_app").hover();

        harness.run();

        harness.snapshot("selection_panel_recording_hover_app_id");
    }

    /// Snapshot test for the selection panel when a static component is selected.
    #[test]
    fn selection_panel_static_component_snapshot() {
        let mut test_context = get_test_context();

        let entity_path = EntityPath::from("static");
        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype(
                RowId::new(),
                TimePoint::STATIC,
                &archetypes::Points2D::new([(0., 0.), (1., 1.), (2., 2.)]),
            )
        });

        let component_path = re_log_types::ComponentPath {
            entity_path,
            component: archetypes::Points2D::descriptor_positions().component,
        };

        test_context
            .selection_state
            .lock()
            .set_selection(Item::ComponentPath(component_path));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 350.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();
        harness.snapshot("selection_panel_component_static");
    }

    /// Snapshot test for the selection panel when a static component that was overwritten is selected.
    #[test]
    fn selection_panel_component_static_overwrite_snapshot() {
        let mut test_context = get_test_context();

        let entity_path = EntityPath::from("static");

        test_context.log_entity(entity_path.clone(), |builder| {
            builder
                .with_archetype(
                    RowId::new(),
                    TimePoint::STATIC,
                    &archetypes::Points2D::new([(0., 0.), (1., 1.), (2., 2.)]),
                )
                .with_archetype(
                    RowId::new(),
                    TimePoint::STATIC,
                    &archetypes::Points2D::new([(0., 0.), (1., 1.), (5., 2.)]),
                )
                .with_archetype(
                    RowId::new(),
                    TimePoint::STATIC,
                    &archetypes::Points2D::new([(0., 0.), (1., 1.), (10., 2.)]),
                )
        });

        test_context
            .selection_state
            .lock()
            .set_selection(Item::ComponentPath(re_log_types::ComponentPath {
                entity_path,
                component: archetypes::Points2D::descriptor_positions().component,
            }));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 350.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();
        harness.snapshot("selection_panel_component_static_overwrite");
    }

    /// Snapshot test for the selection panel when a static named transform component that was
    /// logged multiple times is selected.
    ///
    /// Named transforms are the exception to static overwrite semantics: the store preserves all
    /// of them, so the panel must not claim that data was overwritten.
    /// See `re_chunk_store::preserves_static_transforms`, #12853 and RR-4887 for more info.
    #[test]
    fn selection_panel_component_static_transform_overwrite_snapshot() {
        let mut test_context = get_test_context();

        let entity_path = EntityPath::from("tf_static");

        // A single static chunk with multiple transform rows, mirroring how a `/tf_static` MCAP
        // topic is loaded: one entity carrying one transform per parent/child frame pair.
        test_context.log_entity(entity_path.clone(), |builder| {
            builder
                .with_archetype(
                    RowId::new(),
                    TimePoint::STATIC,
                    &archetypes::Transform3D::default()
                        .with_parent_frame("world")
                        .with_child_frame("camera"),
                )
                .with_archetype(
                    RowId::new(),
                    TimePoint::STATIC,
                    &archetypes::Transform3D::default()
                        .with_parent_frame("world")
                        .with_child_frame("lidar"),
                )
                .with_archetype(
                    RowId::new(),
                    TimePoint::STATIC,
                    &archetypes::Transform3D::default()
                        .with_parent_frame("odom")
                        .with_child_frame("base_link"),
                )
        });

        test_context
            .selection_state
            .lock()
            .set_selection(Item::ComponentPath(re_log_types::ComponentPath {
                entity_path,
                component: archetypes::Transform3D::descriptor_child_frame().component,
            }));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 350.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();
        harness.snapshot("selection_panel_component_static_transform_overwrite");
    }

    /// Snapshot test for the selection panel when a static component with additional time information is
    /// selected (which means a user error).
    #[test]
    fn selection_panel_component_static_hybrid_snapshot() {
        let mut test_context = get_test_context();

        let entity_path = EntityPath::from("hybrid");

        let timeline_frame = Timeline::new("frame_nr", TimeType::Sequence);
        let timeline_other = Timeline::new("other_time", TimeType::Sequence);

        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype(
                RowId::new(),
                TimePoint::STATIC,
                &archetypes::Points2D::new([(0., 0.), (1., 1.), (2., 2.)]),
            )
        });
        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype(
                RowId::new(),
                [(timeline_frame, 1)],
                &archetypes::Points2D::new([(0., 0.), (1., 1.), (2., 2.)]),
            )
        });
        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype(
                RowId::new(),
                [(timeline_frame, 1)],
                &archetypes::Points2D::new([(0., 0.), (1., 1.), (2., 2.)]),
            )
        });
        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype(
                RowId::new(),
                [(timeline_other, 10)],
                &archetypes::Points2D::new([(0., 0.), (1., 1.), (2., 2.)]),
            )
        });

        test_context
            .selection_state
            .lock()
            .set_selection(Item::ComponentPath(re_log_types::ComponentPath {
                entity_path,
                component: archetypes::Points2D::descriptor_positions().component,
            }));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 350.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();
        harness.snapshot("selection_panel_component_hybrid_overwrite");
    }

    #[test]
    fn selection_panel_view_snapshot() {
        let mut test_context = get_test_context();
        test_context.register_view_class::<TestView>();

        let entity_path = EntityPath::from("static");
        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype(
                RowId::new(),
                TimePoint::STATIC,
                &MyPoints::new([MyPoint::default()]),
            )
        });

        let view_id = test_context.setup_viewport_blueprint(|_ctx, blueprint| {
            blueprint
                .add_view_at_root(ViewBlueprint::new_with_root_wildcard(TestView::identifier()))
        });

        test_context
            .selection_state
            .lock()
            .set_selection(Item::View(view_id));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 500.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();

        harness.snapshot("selection_panel_view");
    }

    #[test]
    fn selection_panel_view_entity_no_visualizable_snapshot() {
        let mut test_context = get_test_context();
        test_context.register_view_class::<TestView>();

        let entity_path = EntityPath::from("points2d");
        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype(
                RowId::new(),
                TimePoint::STATIC,
                &archetypes::Points2D::new([(0., 0.), (1., 1.), (2., 2.)]),
            )
        });

        let view_id = test_context.setup_viewport_blueprint(|_ctx, blueprint| {
            blueprint
                .add_view_at_root(ViewBlueprint::new_with_root_wildcard(TestView::identifier()))
        });

        // Select component:
        test_context
            .selection_state
            .lock()
            .set_selection(Item::View(view_id));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 500.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();

        harness.snapshot("selection_panel_view_entity_no_visualizable");
    }

    #[test]
    fn selection_panel_view_entity_no_match_snapshot() {
        let mut test_context = get_test_context();
        test_context.register_view_class::<TestView>();

        let view_id = test_context.setup_viewport_blueprint(|_ctx, blueprint| {
            blueprint.add_view_at_root(ViewBlueprint::new(
                TestView::identifier(),
                RecommendedView::new_single_entity("does_not_exist"),
            ))
        });

        // Select component:
        test_context
            .selection_state
            .lock()
            .set_selection(Item::View(view_id));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 500.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();

        harness.snapshot("selection_panel_view_entity_no_match");
    }

    /// Helper to set the active timeline on the time control.
    fn set_active_timeline(test_context: &TestContext, timeline_name: &'static str) {
        let store_id = test_context.active_store_id();
        test_context.send_time_commands(
            store_id,
            [TimeControlCommand::SetActiveTimeline(timeline_name.into())],
        );
        test_context.handle_system_commands(&egui::Context::default());
    }

    /// Snapshot test for the selection panel when multiple things are logged to the
    /// same temporal time point (the "latest-all" scenario).
    ///
    /// Each `log_entity` call creates a separate chunk, and `latest_all` returns all of them.
    #[test]
    fn selection_panel_component_temporal_latest_all_snapshot() {
        let mut test_context = get_test_context();

        let entity_path = EntityPath::from("temporal_latest_all");

        // Log 3 separate chunks at the same time point, each with a single Position2D.
        let timeline = Timeline::new("frame_nr", TimeType::Sequence);
        for points in [[(1.0, 2.0)], [(3.0, 4.0)], [(5.0, 6.0)]] {
            test_context.log_entity(entity_path.clone(), |builder| {
                builder.with_archetype(
                    RowId::new(),
                    [(timeline, 42)],
                    &archetypes::Points2D::new(points),
                )
            });
        }

        set_active_timeline(&test_context, "frame_nr");

        test_context
            .selection_state
            .lock()
            .set_selection(Item::ComponentPath(re_log_types::ComponentPath {
                entity_path,
                component: archetypes::Points2D::descriptor_positions().component,
            }));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 450.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();
        harness.snapshot("selection_panel_component_temporal_latest_all");
    }

    /// Snapshot test for the selection panel when multiple chunks with multiple instances
    /// are logged at the same temporal time point.
    #[test]
    fn selection_panel_component_temporal_latest_all_multi_instance_snapshot() {
        let mut test_context = get_test_context();

        let entity_path = EntityPath::from("multi_instance_latest_all");

        let timeline = Timeline::new("frame_nr", TimeType::Sequence);

        // First chunk: 3 positions
        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype(
                RowId::new(),
                [(timeline, 42)],
                &archetypes::Points2D::new([(1.0, 2.0), (3.0, 4.0), (5.0, 6.0)]),
            )
        });

        // Second chunk: 2 positions
        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype(
                RowId::new(),
                [(timeline, 42)],
                &archetypes::Points2D::new([(10.0, 20.0), (30.0, 40.0)]),
            )
        });

        set_active_timeline(&test_context, "frame_nr");

        test_context
            .selection_state
            .lock()
            .set_selection(Item::ComponentPath(re_log_types::ComponentPath {
                entity_path,
                component: archetypes::Points2D::descriptor_positions().component,
            }));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 550.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();
        harness.snapshot("selection_panel_component_temporal_latest_all_multi_instance");
    }

    /// Snapshot test for the selection panel when an *entity* is selected and multiple
    /// things are logged to the same temporal time point (the "latest-all" scenario).
    #[test]
    fn selection_panel_entity_temporal_latest_all_snapshot() {
        let mut test_context = get_test_context();

        let entity_path = EntityPath::from("temporal_latest_all");

        let timeline = Timeline::new("frame_nr", TimeType::Sequence);
        for points in [[(1.0, 2.0)], [(3.0, 4.0)], [(5.0, 6.0)]] {
            test_context.log_entity(entity_path.clone(), |builder| {
                builder.with_archetype(
                    RowId::new(),
                    [(timeline, 42)],
                    &archetypes::Points2D::new(points),
                )
            });
        }

        set_active_timeline(&test_context, "frame_nr");

        test_context
            .selection_state
            .lock()
            .set_selection(Item::from(entity_path));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 200.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();
        harness.snapshot("selection_panel_entity_temporal_latest_all");
    }

    /// Snapshot test for the selection panel when an *entity* is selected and multiple
    /// things are logged as static in separate chunks.
    #[test]
    fn selection_panel_entity_static_latest_all_snapshot() {
        let mut test_context = get_test_context();

        let entity_path = EntityPath::from("static_latest_all");

        for points in [[(1.0, 2.0)], [(3.0, 4.0)], [(5.0, 6.0)]] {
            test_context.log_entity(entity_path.clone(), |builder| {
                builder.with_archetype(
                    RowId::new(),
                    TimePoint::STATIC,
                    &archetypes::Points2D::new(points),
                )
            });
        }

        test_context
            .selection_state
            .lock()
            .set_selection(Item::from(entity_path));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 200.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();
        harness.snapshot("selection_panel_entity_static_latest_all");
    }

    /// Snapshot of a selected component in a recording with a manifest. Each of `layers` logs
    /// the component in its own chunk at its own frame, from the layer of an asset or of the
    /// recording itself for `None`. With no layers, the manifest has no layer column, like one
    /// read from an RRD file. The snapshot is taken while the pointer is over `hovered_label`.
    fn component_layers_snapshot(
        layers: &[(Option<&str>, &str)],
        hovered_label: Option<&str>,
        snapshot_name: &str,
    ) {
        let mut test_context = get_test_context();

        let entity_path = EntityPath::from("points");
        let timeline = Timeline::new("frame_nr", TimeType::Sequence);
        let chunks = (0_i64..)
            .take(layers.len().max(1))
            .map(|frame| {
                re_chunk::Chunk::builder(entity_path.clone())
                    .with_archetype(
                        RowId::new(),
                        [(timeline, frame)],
                        &archetypes::Points2D::new([(frame as f32, 0.0)]),
                    )
                    .build()
                    .unwrap()
            })
            .collect_vec();

        let store_id = test_context.active_store_id();
        let mut raw = re_chunk_index::RawRrdManifest::build_in_memory_from_chunks(
            store_id.clone(),
            chunks.iter(),
        )
        .unwrap();
        if !layers.is_empty() {
            let segment_ids = layers
                .iter()
                .map(|(asset_id, _)| {
                    SegmentId::from(asset_id.unwrap_or_else(|| store_id.recording_id().as_str()))
                })
                .collect_vec();
            let layer_names = layers
                .iter()
                .map(|(_, layer)| LayerName::try_new(*layer).unwrap())
                .collect_vec();
            raw = raw.with_segment_layers(&segment_ids, &layer_names).unwrap();
        }

        test_context.add_rrd_manifest(std::sync::Arc::new(
            re_chunk_index::RrdManifest::try_new(&raw).unwrap(),
        ));
        test_context.add_chunks(chunks.into_iter());
        set_active_timeline(&test_context, "frame_nr");

        test_context
            .selection_state
            .lock()
            .set_selection(Item::ComponentPath(re_log_types::ComponentPath {
                entity_path,
                component: archetypes::Points2D::descriptor_positions().component,
            }));

        let viewport_blueprint = ViewportBlueprint::from_db(
            test_context.active_blueprint(),
            &LatestAtQuery::latest(blueprint_timeline()),
        );

        let mut harness = test_context
            .setup_kittest_for_rendering_ui([400.0, 350.0])
            .build_ui(|ui| {
                selection_panel_ui(&test_context, &viewport_blueprint, ui);
            });

        harness.run();
        if let Some(hovered_label) = hovered_label {
            harness.get_by_label(hovered_label).hover();
            harness.run();
        }
        harness.snapshot(snapshot_name);
    }

    /// A component in a recording without layers has no layer row.
    #[test]
    fn selection_panel_component_no_layers_snapshot() {
        component_layers_snapshot(&[], None, "selection_panel_component_no_layers");
    }

    /// A component from a single layer names that layer.
    #[test]
    fn selection_panel_component_one_layer_snapshot() {
        component_layers_snapshot(
            &[(None, "base")],
            None,
            "selection_panel_component_one_layer",
        );
    }

    /// A component from two layers lists both.
    #[test]
    fn selection_panel_component_two_layers_snapshot() {
        component_layers_snapshot(
            &[(None, "base"), (None, "annotations")],
            None,
            "selection_panel_component_two_layers",
        );
    }

    /// A component from a layer of the recording and two layers of an asset lists the layer,
    /// then the asset once. Hovering the asset shows its layers.
    #[test]
    fn selection_panel_component_asset_layers_snapshot() {
        component_layers_snapshot(
            &[
                (None, "base"),
                (Some("robot"), "mesh"),
                (Some("robot"), "collision"),
            ],
            Some("robot"),
            "selection_panel_component_asset_layers",
        );
    }

    /// In a horizontal parent, the "Horizontal" kind is disabled and can't be picked.
    #[test]
    fn container_kind_same_as_linear_parent_is_disabled() {
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(re_ui::apply_style_and_install_loaders)
            .build_ui_state(
                |ui, kind| container_kind_selection_ui(ui, kind, Some(ContainerKind::Horizontal)),
                ContainerKind::Vertical,
            );
        harness.get_by_label("Container kind").click();
        harness.run();

        for (label, expected_disabled) in [
            ("Tabs", false),
            ("Grid", false),
            ("Horizontal", true),
            ("Vertical", false),
        ] {
            let disabled = harness.get_by_label(label).accesskit_node().is_disabled();
            assert_eq!(disabled, expected_disabled, "disabled state of {label:?}");
        }

        harness.get_by_label("Horizontal").click();
        harness.run();
        assert_eq!(
            *harness.state(),
            ContainerKind::Vertical,
            "clicking a disabled kind should not change the kind"
        );
    }

    /// Contents are visible only if they and all their ancestor containers are visible.
    #[test]
    fn contents_and_ancestors_visibility() {
        // Root container with two views and an inner container holding one view.
        let check = |hide_view: bool, hide_inner: bool, hide_root: bool, expected: [bool; 4]| {
            let mut test_context = TestContext::new();

            let mut view = ViewBlueprint::new_with_root_wildcard(TestView::identifier());
            let sibling = ViewBlueprint::new_with_root_wildcard(TestView::identifier());
            let inner_view = ViewBlueprint::new_with_root_wildcard(TestView::identifier());
            view.visible = !hide_view;

            let inner = ContainerBlueprint {
                contents: vec![Contents::View(inner_view.id)],
                visible: !hide_inner,
                ..Default::default()
            };
            let root = ContainerBlueprint {
                contents: vec![
                    Contents::View(view.id),
                    Contents::View(sibling.id),
                    Contents::Container(inner.id),
                ],
                visible: !hide_root,
                ..Default::default()
            };

            test_context.with_blueprint_ctx(|ctx, _| {
                for view in [&view, &sibling, &inner_view] {
                    view.save_to_blueprint_store(&ctx);
                }
                for container in [&inner, &root] {
                    container.save_to_blueprint_store(&ctx);
                }
                ctx.save_blueprint_archetype(
                    re_viewport_blueprint::VIEWPORT_PATH.into(),
                    &blueprint_archetypes::ViewportBlueprint::new()
                        .with_root_container(root.id)
                        .with_auto_layout(false)
                        .with_auto_views(false),
                );
            });
            test_context.handle_system_commands(&egui::Context::default());

            let viewport = ViewportBlueprint::from_db(
                test_context.active_blueprint(),
                &LatestAtQuery::latest(blueprint_timeline()),
            );
            assert_eq!(viewport.views.len(), 3);
            assert_eq!(viewport.containers.len(), 2);

            let actual = [
                Contents::View(view.id),
                Contents::View(sibling.id),
                Contents::Container(inner.id),
                Contents::View(inner_view.id),
            ]
            .map(|contents| is_contents_and_ancestors_visible(&viewport, &contents));
            assert_eq!(
                actual, expected,
                "hide_view={hide_view}, hide_inner={hide_inner}, hide_root={hide_root}; \
                 [view, sibling, inner container, inner view]"
            );
        };

        check(false, false, false, [true, true, true, true]);
        check(true, false, false, [false, true, true, true]);
        check(false, true, false, [true, true, false, false]);
        check(false, false, true, [false, false, false, false]);
    }
}
