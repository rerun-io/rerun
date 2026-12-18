use std::sync::Arc;

use egui::collapsing_header::CollapsingState;
use egui::{RichText, WidgetInfo};
use re_data_ui::AppUi as _;
use re_data_ui::item_ui::{entity_db_button_ui, table_id_button_ui};
use re_log_channel::LogSource;
use re_log_types::TableId;
use re_redap_browser::{EXAMPLES_ORIGIN, RedapServers};
use re_ui::list_item::{LabelContent, ListItemContentButtonsExt as _};
use re_ui::{ContextExt as _, OnResponseExt as _, UiExt as _, UiLayout, icons, list_item};
use re_uri::dataset_hierarchy_leaf_name;
use re_viewer_context::viewer_url::ViewerUrl;
use re_viewer_context::{
    AppContext, Item, RecordingOrLocalTable, RedapEntryKind, Route, SystemCommand,
    SystemCommandSender as _,
};

use crate::RecordingPanelCommand;
use crate::data::{
    AppIdData, DatasetData, EntryData, EntryTreeNode, FailedEntryData, RecordingPanelData,
    RemoteTableData, SegmentData, ServerData, ServerEntriesData, ServerLeafEntry,
};

#[derive(Debug, Clone, Default)]
pub struct RecordingPanel {
    commands: Vec<RecordingPanelCommand>,

    /// Selected items waiting to be revealed when the panel is shown.
    /// Entries whose parent folders need an unloaded dataset list remain here for retry.
    pending_expansion: Vec<Item>,
}

impl RecordingPanel {
    pub fn send_command(&mut self, command: RecordingPanelCommand) {
        self.commands.push(command);
    }

    /// Notify the panel even when hidden, so the latest selection is revealed when shown.
    pub fn on_selection_changed(&mut self, selection: &re_viewer_context::ItemCollection) {
        self.pending_expansion = selection.iter_items().cloned().collect();
    }

    pub fn show_panel(
        &mut self,
        ctx: &AppContext<'_>,
        ui: &mut egui::Ui,
        servers: &RedapServers,
        hide_examples: bool,
    ) {
        re_tracing::profile_function!();
        let recording_panel_data = RecordingPanelData::new(ctx, servers, hide_examples);

        for command in self.commands.drain(..) {
            match command {
                RecordingPanelCommand::SelectNextRecording => {
                    shift_through_recordings(ctx, &recording_panel_data, 1);
                }
                RecordingPanelCommand::SelectPreviousRecording => {
                    shift_through_recordings(ctx, &recording_panel_data, -1);
                }
            }
        }

        // Consume resolved requests so subsequent frames preserve manual collapses.
        self.pending_expansion
            .retain(|item| !expand_parents_for_item(ctx, &recording_panel_data, item));

        ui.name_panel("Sources panel");

        ui.panel_content(|ui| {
            ui.panel_title_bar_with_buttons(
                "Sources",
                Some("Your Rerun DB servers, opened recordings, and tables."),
                |ui| {
                    add_button_ui(ctx, ui, &recording_panel_data);
                },
            );
        });

        egui::ScrollArea::both()
            .id_salt("recordings_scroll_area")
            .auto_shrink([false, false]) // shrinking forces to limit maximum height of the recording panel
            .show(ui, |ui| {
                ui.panel_content(|ui| {
                    let style = list_item::ListItemStyle::default()
                        .with_background_inset(ui.tokens().panel_list_item_background_inset())
                        .with_corner_radius(ui.tokens().normal_corner_radius());
                    re_ui::list_item::list_item_scope_with_style(
                        ui,
                        "recording panel",
                        style,
                        |ui| {
                            all_sections_ui(ctx, ui, &recording_panel_data);
                        },
                    )
                    .response
                    .widget_info(|| {
                        WidgetInfo::labeled(egui::Role::Pane, true, "_recording_panel")
                    });
                });
            });
    }
}

fn shift_through_recordings(
    ctx: &AppContext<'_>,
    recording_panel_data: &RecordingPanelData<'_>,
    direction: isize,
) {
    let Some(store_context) = ctx.active_store_context else {
        return;
    };
    let current_store_id = store_context.recording.store_id();

    #[expect(clippy::cast_possible_wrap)]
    if let Some((idx, store_collection)) =
        recording_panel_data.collection_from_recording(current_store_id)
    {
        let len = store_collection.len() as isize;
        let new_idx = ((idx as isize + direction + len) % len) as usize;

        // TODO(#11792): this whole feature would be massively more useful if we left the selection
        // alone and tried to maintain viewer state when switching recording (including current
        // timeline, time point, selection, etc.)
        ctx.command_sender()
            .send_system(SystemCommand::SetSelection(
                Item::StoreId(store_collection[new_idx].store_id().clone()).into(),
            ));
    }
}

fn add_button_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    _recording_panel_data: &RecordingPanelData<'_>,
) {
    ui.add(
        ui.small_icon_button_widget(&re_ui::icons::ADD, "Add…")
            .on_hover_text("Open a file or connect to Rerun DB")
            .on_menu(|ui| {
                if re_ui::UICommand::OpenFile
                    .menu_button_ui(ui, ctx.command_sender())
                    .clicked()
                {
                    ui.close();
                }
                if re_ui::UICommand::OpenUrlDialog
                    .menu_button_ui(ui, ctx.command_sender())
                    .clicked()
                {
                    ui.close();
                }
                if re_ui::UICommand::OpenAddServerDialog
                    .menu_button_ui(ui, ctx.command_sender())
                    .clicked()
                {
                    ui.close();
                }

                // Show some nice debugging tools in debug builds.
                #[cfg(debug_assertions)]
                {
                    ui.separator();
                    ui.debug_only_badge();

                    if ui.button("Print recording entity DBs").clicked() {
                        let recording_entity_dbs = ctx
                            .store_bundle()
                            .entity_dbs()
                            .filter(|entity_db| entity_db.store_id().is_recording())
                            .collect::<Vec<_>>();
                        let _err = re_error::try_println!(
                            "Recording entity DBs:\n{recording_entity_dbs:#?}\n"
                        );
                    }

                    if ui.button("Print recording panel data").clicked() {
                        let _err = re_error::try_println!(
                            "Recording panel data:\n{_recording_panel_data:#?}\n"
                        );
                    }
                }
            }),
    );
}

fn all_sections_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    recording_panel_data: &RecordingPanelData<'_>,
) {
    //
    // Welcome and examples
    //

    if recording_panel_data.show_example_section {
        welcome_item_ui(ctx, ui, recording_panel_data);
    }

    //
    // Empty placeholder
    //

    if recording_panel_data.is_empty() {
        ui.add_space(f32::from(ui.tokens().view_padding()));
        ui.weak("Click + to add a recording, connect to Rerun DB, or drag and drop a file directly to the viewer");
    }

    //
    // Servers
    //

    for server_data in &recording_panel_data.servers {
        server_section_ui(ctx, ui, server_data);
    }

    //
    // Live and imported recordings
    //

    recording_section_ui(
        ctx,
        ui,
        "Live",
        &recording_panel_data.live_recordings,
        &[],
        &[],
    );
    recording_section_ui(
        ctx,
        ui,
        "Imported",
        &recording_panel_data.imported_recordings,
        &recording_panel_data.local_tables,
        &recording_panel_data.loading_receivers,
    );

    // Add space at the end of the recordings panel
    ui.add_space(8.0);
}

fn recording_section_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    title: &'static str,
    apps: &[AppIdData<'_>],
    tables: &[TableId],
    loading_receivers: &[Arc<LogSource>],
) {
    if apps.is_empty() && tables.is_empty() && loading_receivers.is_empty() {
        return;
    }

    let id = ui.make_persistent_id(title);
    if ui
        .list_item()
        .header()
        .show_hierarchical_with_children(
            ui,
            id,
            true,
            list_item::LabelContent::header(title),
            |ui| {
                for app_id_data in apps {
                    app_id_section_ui(ctx, ui, app_id_data);
                }

                for table_id in tables {
                    table_item_ui(ctx, ui, table_id);
                }

                loading_receivers_ui(ctx, ui, loading_receivers);
            },
        )
        .item_response
        .clicked()
    {
        let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, true);
        state.toggle(ui);
        state.store(ui.ctx());
    }
}

fn welcome_item_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    recording_panel_data: &RecordingPanelData<'_>,
) {
    let item = Item::welcome_page();
    let selected = ctx.is_selected_or_loading(&item);
    let active = matches!(
        ctx.route(),
        Route::RedapServer(origin) if origin == &*EXAMPLES_ORIGIN
    );

    let title = list_item::LabelContent::new("Welcome to rerun")
        .strong(true)
        .with_icon(&icons::HOME);

    let list_item = ui.list_item().header().selected(selected).active(active);

    let response = if recording_panel_data.example_apps.is_empty()
        && recording_panel_data.loading_examples.is_empty()
    {
        list_item.show_flat(ui, title)
    } else {
        list_item
            .show_hierarchical_with_children(
                ui,
                ui.make_persistent_id("example items"),
                true,
                title,
                |ui| {
                    for app_id_data in &recording_panel_data.example_apps {
                        app_id_section_ui(ctx, ui, app_id_data);
                    }
                    loading_receivers_ui(ctx, ui, &recording_panel_data.loading_examples);
                },
            )
            .item_response
    };

    ctx.handle_select_hover_drag_interactions(&response, item.clone(), false);
    ctx.handle_select_focus_sync(&response, item);

    if response.clicked() {
        re_redap_browser::switch_to_welcome_screen(ctx.command_sender());
    }
}

// ---

fn server_title(ctx: &AppContext<'_>, origin: &re_uri::Origin, is_internal: bool) -> String {
    if is_internal {
        "Viewer catalog".to_owned()
    } else {
        let host = origin.format_host();
        if origin.scheme == re_uri::Scheme::RerunHttps && origin.port == 443 {
            host
        } else if ctx.egui_ctx.is_test() {
            format!("{host}:XXXX")
        } else {
            format!("{host}:{}", origin.port)
        }
    }
}

fn server_section_ui(ctx: &AppContext<'_>, ui: &mut egui::Ui, server_data: &ServerData<'_>) {
    let ServerData {
        origin,
        is_active,
        is_selected,
        is_internal,
        is_registering,
        entries_data,
    } = server_data;

    // We hide the section for the internal catalog, until we actually have data.
    // This mirrors the behavior of the local sections in the recording panel.
    if !server_data.is_visible() {
        return;
    }

    let mut content = list_item::LabelContent::header(server_title(ctx, origin, *is_internal))
        .with_menu_button(&icons::MORE, "Actions", move |ui| {
            for command in re_viewer_context::RedapServerCommand::all_for_server(origin) {
                if command.requires_editable_server() && *is_internal {
                    continue;
                }
                command.menu_button_ui(ui, ctx.command_sender());
            }
        });

    if *is_registering {
        content = content.with_icon_fn(|ui, rect, _| {
            let reason = ctx.registering_files.get(origin).map_or_else(
                || "Registering data".to_owned(),
                |names| format!("Registering:\n{}", names.join("\n")),
            );
            re_ui::loading_indicator::paint_loading_indicator_inside(
                ui,
                egui::Align2::CENTER_CENTER,
                rect,
                1.0,
                None,
                &reason,
            );
        });
    }

    let item_response = ui
        .list_item()
        .header()
        .selected(*is_selected)
        .active(*is_active)
        .show_hierarchical_with_children(ui, server_item_id(origin), true, content, |ui| {
            server_entries_ui(ctx, ui, entries_data, origin);
        })
        .item_response;

    let item_response = item_response.on_hover_text(origin.to_string());

    ctx.handle_select_hover_drag_interactions(&item_response, server_data.item(), false);
    ctx.handle_select_focus_sync(&item_response, server_data.item());

    if item_response.clicked() {
        ctx.command_sender()
            .send_system(SystemCommand::SetRoute(Route::RedapServer(origin.clone())));
    }
}

fn server_entries_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    entries_data: &ServerEntriesData<'_>,
    origin: &re_uri::Origin,
) {
    match entries_data {
        ServerEntriesData::Loading => {
            ui.list_item_flat_noninteractive(list_item::CustomContent::new(|ui, _| {
                // TODO(emilk): ideally we should show this loading indicator left of the server name,
                // instead of the expand-chevron.
                ui.loading_indicator("Loading server entries");
            }));
        }

        ServerEntriesData::Error {
            message,
            is_auth_error,
        } => {
            if *is_auth_error {
                let response = ui
                    .list_item()
                    .show_flat(
                        ui,
                        list_item::LabelContent::new(
                            egui::RichText::new("Authentication required")
                                .color(ui.visuals().weak_text_color()),
                        ),
                    )
                    .on_hover_text(message);

                if response.clicked() {
                    ctx.command_sender()
                        .send_system(SystemCommand::EditRedapServerModal(
                            re_viewer_context::EditRedapServerModalCommand::new(origin.clone()),
                        ));
                }
            } else {
                ui.list_item_flat_noninteractive(list_item::LabelContent::new(
                    egui::RichText::new("Failed to load entries")
                        .color(ui.visuals().error_fg_color),
                ))
                .on_hover_text(message);
            }
        }

        ServerEntriesData::Loaded { entry_tree } => {
            for node in entry_tree {
                entry_tree_node_ui(ctx, ui, node, origin);
            }
        }
    }
}

fn entry_tree_node_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    node: &EntryTreeNode<'_>,
    origin: &re_uri::Origin,
) {
    match node {
        EntryTreeNode::Entry(ServerLeafEntry::Dataset(dataset)) => {
            dataset_entry_ui(ctx, ui, dataset);
        }
        EntryTreeNode::Entry(ServerLeafEntry::Table(table)) => {
            remote_table_entry_ui(ctx, ui, table);
        }
        EntryTreeNode::Entry(ServerLeafEntry::Failed(failed_entry)) => {
            failed_entry_ui(ctx, ui, failed_entry);
        }
        EntryTreeNode::Folder {
            name,
            path_prefix,
            children,
        } => {
            let item = Item::RedapEntry {
                origin: origin.clone(),
                kind: re_viewer_context::RedapEntryKind::Folder(path_prefix.clone()),
            };
            let route = Route::from_item(&item); // Will always be `Some`, but easy to be defensive.

            let is_selected = ctx.selection().contains_item(&item);
            let is_active = Some(ctx.route()) == route.as_ref();

            let content = list_item::LabelContent::new(name.as_str());
            let id = dataset_group_id(path_prefix);

            let item_response = ui
                .list_item()
                .selected(is_selected)
                .active(is_active)
                .show_hierarchical_with_children(ui, id, false, content, |ui| {
                    for child in children {
                        entry_tree_node_ui(ctx, ui, child, origin);
                    }
                })
                .item_response;

            item_response.context_menu(|ui| {
                if let Some(route) = &route {
                    let url = ViewerUrl::from_route(ctx.store_hub(), route)
                        .and_then(|url| url.sharable_url(None));
                    if ui
                        .add_enabled(url.is_ok(), egui::Button::new("Copy link to folder"))
                        .on_disabled_hover_text("Can't copy a link to this folder")
                        .clicked()
                        && let Ok(url) = url
                    {
                        ctx.command_sender()
                            .send_system(SystemCommand::CopyViewerUrl(url));
                    }
                }

                if ui.button("Copy folder name").clicked() {
                    re_log::info!("Copied {path_prefix:?} to clipboard");
                    ui.copy_text(path_prefix.clone());
                }
            });

            ctx.handle_select_hover_drag_interactions(&item_response, item.clone(), false);
            ctx.handle_select_focus_sync(&item_response, item.clone());

            if item_response.clicked() {
                ctx.command_sender()
                    .send_system(SystemCommand::set_selection(item));
                if let Some(route) = route {
                    ctx.command_sender()
                        .send_system(SystemCommand::SetRoute(route));
                }
            }
        }
    }
}

fn dataset_entry_ui(ctx: &AppContext<'_>, ui: &mut egui::Ui, dataset_entry_data: &DatasetData<'_>) {
    let DatasetData {
        entry_data:
            EntryData {
                origin,
                entry_id,
                name,
                icon,
                is_selected,
                is_active,
            },
        displayed_segments,
    } = dataset_entry_data;

    let item = dataset_entry_data.entry_data.item();
    let list_item = ui.list_item().selected(*is_selected).active(*is_active);

    let mut list_item_content =
        re_ui::list_item::LabelContent::new(dataset_hierarchy_leaf_name(name.as_str()))
            .with_icon(icon);

    let id = dataset_item_id(origin, *entry_id);

    if !displayed_segments.is_empty() {
        list_item_content = list_item_content.with_buttons(|ui| {
            // Close-button:
            let resp = ui
                .small_icon_button(&icons::CLOSE_SMALL, "Close all recordings in this dataset")
                .on_hover_text("Close all recordings in this dataset. This cannot be undone.");

            if resp.clicked() {
                for db in displayed_segments.iter().filter_map(SegmentData::entity_db) {
                    ctx.command_sender()
                        .send_system(SystemCommand::CloseRecordingOrTable(
                            RecordingOrLocalTable::Recording {
                                store_id: db.store_id().clone(),
                            },
                        ));
                }
            }
        });
    }

    let item_response = if displayed_segments.is_empty() {
        list_item.show_hierarchical(ui, list_item_content)
    } else {
        list_item
            .show_hierarchical_with_children(ui, id, true, list_item_content, |ui| {
                for segment in displayed_segments {
                    match segment {
                        SegmentData::Loading { receiver } => receiver_ui(ctx, ui, receiver, true),

                        SegmentData::Loaded { entity_db } => {
                            let include_app_id = false; // we already show it in the parent item
                            let response = entity_db_button_ui(
                                ctx,
                                entity_db,
                                ui,
                                UiLayout::SelectionPanel,
                                include_app_id,
                            );
                            ctx.handle_select_focus_sync(
                                &response,
                                Item::StoreId(entity_db.store_id().clone()),
                            );
                        }
                    }
                }
            })
            .item_response
    };

    let item_response = item_response.on_hover_ui(|ui| {
        ui.label(format!("Dataset: {name}"));
    });

    let new_route = Route::RedapEntry {
        origin: origin.clone(),
        entry_id: *entry_id,
        kind: Some(re_viewer_context::EntryKind::Dataset(
            re_uri::DatasetResource::default(),
        )),
    };

    item_response.context_menu(|ui| {
        let url = ViewerUrl::from_route(ctx.store_hub(), &new_route)
            .and_then(|url| url.sharable_url(None));
        if ui
            .add_enabled(url.is_ok(), egui::Button::new("Copy link to dataset"))
            .on_disabled_hover_text("Can't copy a link to this dataset")
            .clicked()
            && let Ok(url) = url
        {
            ctx.command_sender()
                .send_system(SystemCommand::CopyViewerUrl(url));
        }

        if ui.button("Copy dataset name").clicked() {
            re_log::info!("Copied {name:?} to clipboard");
            ui.copy_text(name.to_string());
        }

        if ui.button("Copy dataset id").clicked() {
            let id = entry_id.id.to_string();
            re_log::info!("Copied {id:?} to clipboard");
            ui.copy_text(id);
        }
    });

    ctx.handle_select_hover_drag_interactions(&item_response, item.clone(), false);
    ctx.handle_select_focus_sync(&item_response, item.clone());

    if item_response.clicked() {
        ctx.command_sender()
            .send_system(SystemCommand::set_selection(item));
        ctx.command_sender()
            .send_system(SystemCommand::SetRoute(new_route));
    }
}

fn remote_table_entry_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    remote_table_data: &RemoteTableData,
) {
    let RemoteTableData {
        entry_data:
            EntryData {
                origin,
                entry_id,
                name,
                icon,
                is_selected,
                is_active,
            },
    } = remote_table_data;

    let item = remote_table_data.entry_data.item();
    let text = RichText::new(dataset_hierarchy_leaf_name(name.as_str()));

    let list_item = ui.list_item().selected(*is_selected).active(*is_active);
    let list_item_content = LabelContent::new(text).with_icon(icon);
    let item_response = list_item.show_hierarchical(ui, list_item_content);

    let new_route = Route::RedapEntry {
        origin: origin.clone(),
        entry_id: *entry_id,
        kind: Some(re_viewer_context::EntryKind::Table),
    };

    item_response.context_menu(|ui| {
        let url = ViewerUrl::from_route(ctx.store_hub(), &new_route)
            .and_then(|url| url.sharable_url(None));
        if ui
            .add_enabled(url.is_ok(), egui::Button::new("Copy link to table"))
            .on_disabled_hover_text("Can't copy a link to this table")
            .clicked()
            && let Ok(url) = url
        {
            ctx.command_sender()
                .send_system(SystemCommand::CopyViewerUrl(url));
        }
    });

    ctx.handle_select_hover_drag_interactions(&item_response, item.clone(), false);
    ctx.handle_select_focus_sync(&item_response, item.clone());

    if item_response.clicked() {
        ctx.command_sender()
            .send_system(SystemCommand::SetRoute(new_route));
        ctx.command_sender()
            .send_system(SystemCommand::set_selection(item));
    }
}

fn failed_entry_ui(ctx: &AppContext<'_>, ui: &mut egui::Ui, failed_entry_data: &FailedEntryData) {
    let FailedEntryData {
        entry_data:
            EntryData {
                origin,
                entry_id,
                name,
                icon,
                is_selected,
                is_active,
            },
        error_msg,
    } = failed_entry_data;

    let item = failed_entry_data.entry_data.item();
    let text = RichText::new(name.as_str()).color(ui.visuals().error_fg_color);

    let list_item = ui.list_item().selected(*is_selected).active(*is_active);
    let list_item_content = LabelContent::new(text).with_icon(icon);
    let item_response = list_item.show_hierarchical(ui, list_item_content);

    if item_response.clicked() {
        ctx.command_sender()
            .send_system(SystemCommand::set_selection(item));
        ctx.command_sender().send_system(SystemCommand::SetRoute(
            re_uri::EntryUri::new(origin.clone(), *entry_id).into(),
        ));
    }

    item_response.on_hover_text(error_msg);
}

// ---

fn app_id_section_ui(ctx: &AppContext<'_>, ui: &mut egui::Ui, local_app_id: &AppIdData<'_>) {
    let AppIdData {
        app_id,
        is_active,
        is_selected,
        loaded_recordings,
    } = local_app_id;

    let item = local_app_id.item();
    let list_item = ui.list_item().selected(*is_selected).active(*is_active);

    let mut list_item_content =
        re_ui::list_item::LabelContent::new(local_app_id.name()).with_icon(&icons::DATASET);

    let id = ui.make_persistent_id(local_app_id.id());

    if !local_app_id.loaded_recordings.is_empty() {
        list_item_content = list_item_content.with_buttons(|ui| {
            // Close-button:
            let resp = ui
                .small_icon_button(&icons::CLOSE_SMALL, "Close all recordings in this dataset")
                .on_hover_text("Close all recordings in this dataset. This cannot be undone.");

            if resp.clicked() {
                ctx.command_sender()
                    .send_system(SystemCommand::CloseApp(app_id.clone()));
            }
        });
    }

    let mut item_response = if loaded_recordings.is_empty() {
        list_item.show_hierarchical(ui, list_item_content)
    } else {
        list_item
            .show_hierarchical_with_children(ui, id, true, list_item_content, |ui| {
                for recording_data in loaded_recordings {
                    let include_app_id = false; // we already show it in the parent item
                    let response = entity_db_button_ui(
                        ctx,
                        recording_data.entity_db,
                        ui,
                        UiLayout::SelectionPanel,
                        include_app_id,
                    );
                    ctx.handle_select_focus_sync(
                        &response,
                        Item::StoreId(recording_data.entity_db.store_id().clone()),
                    );
                }
            })
            .item_response
    };

    item_response = item_response.on_hover_ui(|ui| {
        app_id.app_ui(ctx, ui, UiLayout::Tooltip);
    });

    ctx.handle_select_hover_drag_interactions(&item_response, item.clone(), false);
    ctx.handle_select_focus_sync(&item_response, item);
    if list_item::ListItem::gained_focus_via_arrow_key(ui.ctx(), item_response.id) {
        ctx.command_sender()
            .send_system(SystemCommand::ActivateApp(app_id.clone()));
    }

    if item_response.clicked() {
        //TODO(ab): shouldn't this be done by handle_select_hover_drag_interactions?
        ctx.command_sender()
            .send_system(SystemCommand::ActivateApp(app_id.clone()));
    }
}

fn table_item_ui(ctx: &AppContext<'_>, ui: &mut egui::Ui, table_id: &TableId) {
    table_id_button_ui(ctx, ui, table_id, UiLayout::SelectionPanel);
}

fn loading_receivers_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    loading_receivers: &[Arc<LogSource>],
) {
    for receiver in loading_receivers {
        receiver_ui(ctx, ui, receiver, false);
    }
}

fn receiver_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    receiver: &LogSource,
    show_hierarchal: bool,
) {
    let Some(name) = receiver.loading_name() else {
        return;
    };

    let selected = ctx.is_selected_or_loading(&Item::DataSource(receiver.clone()));

    let label_content = re_ui::list_item::LabelContent::new(&name)
        .with_icon_fn(|ui, rect, visuals| {
            re_ui::loading_indicator::paint_loading_indicator_inside(
                ui,
                egui::Align2::CENTER_CENTER,
                rect,
                1.0,
                Some(visuals.text_color()),
                "Loading data source",
            );
        })
        .with_buttons(|ui| {
            let resp = ui
                .small_icon_button(&re_ui::icons::REMOVE, "Disconnect")
                .on_hover_text("Disconnect from this source");

            if resp.clicked() {
                ctx.connected_receivers.remove(receiver);
            }
        });

    let response = if show_hierarchal {
        ui.list_item()
            .selected(selected)
            .show_hierarchical(ui, label_content)
    } else {
        ui.list_item()
            .selected(selected)
            .show_flat(ui, label_content)
    };

    response.context_menu(|ui| {
        let url = ViewerUrl::from_data_source(receiver).and_then(|url| url.sharable_url(None));
        if ui
            .add_enabled(url.is_ok(), egui::Button::new("Copy link to segment"))
            .on_disabled_hover_text(if let Err(err) = url.as_ref() {
                format!("Can't copy a link to this segment: {err}")
            } else {
                "Can't copy a link to this segment".to_owned()
            })
            .clicked()
            && let Ok(url) = url
        {
            ctx.command_sender()
                .send_system(SystemCommand::CopyViewerUrl(url));
        }

        if ui.button("Copy segment name").clicked() {
            re_log::info!("Copied {name:?} to clipboard");
            ui.copy_text(name);
        }
    });
}

/// Force the server item and all ancestor folder nodes for `item` to be expanded.
///
/// Returns `true` once expansion completes or the item needs no expansion.
/// Returns `false` while the server or catalog entry is unavailable;
/// the caller should retry next frame.
fn expand_parents_for_item(
    ctx: &AppContext<'_>,
    recording_panel_data: &RecordingPanelData<'_>,
    item: &Item,
) -> bool {
    match item {
        Item::RedapServer(origin) => {
            expand_node(ctx.egui_ctx, server_item_id(origin));
            true
        }

        Item::RedapEntry { origin, kind } => match kind {
            RedapEntryKind::Folder(path) => {
                expand_node(ctx.egui_ctx, server_item_id(origin));
                for ancestor in ancestor_folder_paths(path) {
                    expand_node(ctx.egui_ctx, dataset_group_id(ancestor));
                }
                true
            }
            RedapEntryKind::Entry(entry_id) => expand_parent_folders_for_entry(
                ctx.egui_ctx,
                recording_panel_data,
                origin,
                *entry_id,
            ),
        },

        Item::StoreId(store_id) => {
            // Segment URLs select the recording, not its dataset entry. The recording can
            // already be loaded while its Sources ancestors are collapsed or its catalog
            // metadata is still loading.
            let Some(recording) = ctx.store_hub().entity_db(store_id) else {
                return true;
            };
            let re_entity_db::entity_db::EntityDbClass::DatasetSegment(uri) =
                recording.store_class()
            else {
                return true;
            };
            let entry_id = uri.dataset_id.into();
            if !expand_parent_folders_for_entry(
                ctx.egui_ctx,
                recording_panel_data,
                &uri.origin,
                entry_id,
            ) {
                return false;
            }
            expand_node(ctx.egui_ctx, dataset_item_id(&uri.origin, entry_id));
            true
        }
        _ => true,
    }
}

fn expand_node(egui_ctx: &egui::Context, id: egui::Id) {
    let mut state = CollapsingState::load_with_default_open(egui_ctx, id, true);
    state.set_open(true);
    state.store(egui_ctx);
}

/// The reveal pass needs this ID even when collapsed ancestors prevent creation of the dataset UI.
fn dataset_item_id(origin: &re_uri::Origin, entry_id: re_log_types::EntryId) -> egui::Id {
    egui::Id::unique((origin, entry_id, "dataset_item"))
}

fn server_item_id(origin: &re_uri::Origin) -> egui::Id {
    egui::Id::unique((origin, "server_item"))
}

fn dataset_group_id(path_prefix: &str) -> egui::Id {
    egui::Id::unique(("dataset_group", path_prefix))
}

fn expand_parent_folders_for_entry(
    egui_ctx: &egui::Context,
    data: &RecordingPanelData<'_>,
    origin: &re_uri::Origin,
    entry_id: re_log_types::EntryId,
) -> bool {
    for server in &data.servers {
        if &server.origin != origin {
            continue;
        }
        let ServerEntriesData::Loaded { entry_tree } = &server.entries_data else {
            return false;
        };

        if expand_folder_nodes_containing_entry(egui_ctx, entry_tree, entry_id) {
            expand_node(egui_ctx, server_item_id(origin));
            return true;
        }
    }

    false
}

fn expand_folder_nodes_containing_entry(
    egui_ctx: &egui::Context,
    nodes: &[EntryTreeNode<'_>],
    entry_id: re_log_types::EntryId,
) -> bool {
    for node in nodes {
        match node {
            EntryTreeNode::Entry(entry) => {
                if entry.entry_id() == entry_id {
                    return true;
                }
            }
            EntryTreeNode::Folder {
                path_prefix,
                children,
                ..
            } => {
                if expand_folder_nodes_containing_entry(egui_ctx, children, entry_id) {
                    expand_node(egui_ctx, dataset_group_id(path_prefix));
                    return true;
                }
            }
        }
    }
    false
}

/// Iterate every ancestor folder path of `dotted_name`, shallowest first,
/// including `dotted_name` itself. `"a.b.c"` → `"a"`, `"a.b"`, `"a.b.c"`. Allocation-free.
fn ancestor_folder_paths(dotted_name: &str) -> impl Iterator<Item = &str> {
    std::iter::chain(
        dotted_name
            .match_indices(re_uri::DATASET_HIERARCHY_SEPARATOR)
            .map(|(idx, _)| &dotted_name[..idx]),
        std::iter::once(dotted_name),
    )
    .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    use super::ancestor_folder_paths;

    #[test]
    fn ongoing_registration_snapshot() {
        let test_context = re_test_context::TestContext::default();
        let server = super::ServerData {
            origin: re_uri::Origin::test(),
            is_active: false,
            is_selected: false,
            is_internal: true,
            is_registering: true,
            entries_data: super::ServerEntriesData::Loaded {
                entry_tree: Vec::new(),
            },
        };
        let registering_files = std::iter::once((
            server.origin.clone(),
            vec![
                "data/recording.rrd".to_owned(),
                "data/points.rrd".to_owned(),
            ],
        ))
        .collect();
        let mut harness = test_context
            .setup_kittest_for_rendering_ui(egui::vec2(280.0, 160.0))
            .build_ui(|ui| {
                test_context.run_ui(ui, |ctx, ui| {
                    let app_ctx = super::AppContext {
                        registering_files: &registering_files,
                        ..ctx.app_ctx.clone()
                    };
                    re_ui::list_item::list_item_scope(ui, "recording panel", |ui| {
                        super::server_section_ui(&app_ctx, ui, &server);
                    });
                });
            });

        harness.step();
        harness.snapshot("ongoing_registration");
        assert_eq!(
            harness
                .get_by_label("Registering:\ndata/recording.rrd\ndata/points.rrd")
                .accesskit_node()
                .role(),
            egui::Role::ProgressIndicator
        );
    }

    #[test]
    fn ancestor_folder_paths_basic() {
        let collect = |p| ancestor_folder_paths(p).collect::<Vec<_>>();
        assert_eq!(collect("a.b.c"), vec!["a", "a.b", "a.b.c"]);
        assert_eq!(collect("a"), vec!["a"]);
        assert_eq!(collect(""), Vec::<&str>::new());
    }
}
