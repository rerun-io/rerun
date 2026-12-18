// Run the example with `cargo r -p re_ui --example re_ui_example`

#![expect(clippy::print_stdout)] // Example

mod drag_and_drop;
mod hierarchical_drag_and_drop;
mod right_panel;

use crossbeam::channel::Receiver;
use egui::{ComboBox, Modifiers, Rect, ScrollArea, Widget as _};
use re_ui::filter_widget::{FilterState, format_matching_text};
use re_ui::list_item::ListItemContentButtonsExt as _;
use re_ui::menu::menu_style;
use re_ui::notifications::NotificationUi;
use re_ui::syntax_highlighting::SyntaxHighlightedBuilder;
use re_ui::text_edit::{ReTextEdit, TextEditVariant};
use re_ui::{
    ComboItem, ComboItemHeader, ContextExt as _, DesignTokens, Help, OnResponseExt as _,
    ShortcutText, Size, UICommand, UICommandSender, UiExt as _, WindowFrameConfig, icons,
    list_item,
};

/// Sender that queues up the execution of a command.
pub struct CommandSender(crossbeam::channel::Sender<UICommand>);

impl UICommandSender for CommandSender {
    /// Send a command to be executed.
    fn send_ui(&self, command: UICommand) {
        // The only way this can fail is if the receiver has been dropped.
        re_quota_channel::send_crossbeam(&self.0, command).ok();
    }
}

/// Receiver for the [`CommandSender`]
pub struct CommandReceiver(crossbeam::channel::Receiver<UICommand>);

impl CommandReceiver {
    /// Receive a command to be executed if any is queued.
    pub fn recv(&self) -> Option<UICommand> {
        // The only way this can fail (other than being empty)
        // is if the sender has been dropped.
        self.0.try_recv().ok()
    }
}

/// Creates a new command channel.
fn command_channel() -> (CommandSender, CommandReceiver) {
    let (sender, receiver) = crossbeam::channel::bounded(256);
    (CommandSender(sender), CommandReceiver(receiver))
}

fn main() -> eframe::Result {
    re_log::setup_logging();

    let native_options = eframe::NativeOptions {
        viewport: re_ui::viewport_with_window_chrome(
            egui::ViewportBuilder::default()
                .with_app_id("re_ui_example")
                .with_inner_size([1200.0, 800.0]),
            re_ui::custom_window_decorations_default(),
        ),

        ..Default::default()
    };

    eframe::run_native(
        "re_ui example app",
        native_options,
        Box::new(move |cc| {
            re_ui::apply_style_and_install_loaders(&cc.egui_ctx);
            Ok(Box::new(ExampleApp::new(cc.egui_ctx.clone())))
        }),
    )
}

pub struct ExampleApp {
    notifications: NotificationUi,

    /// Listens to the local text log stream
    text_log_rx: Receiver<re_log::LogMsg>,

    tree: egui_tiles::Tree<Tab>,

    /// regular modal
    modal_handler: re_ui::modal::ModalHandler,

    /// modal with full span mode
    full_span_modal_handler: re_ui::modal::ModalHandler,

    show_left_panel: bool,
    show_right_panel: bool,
    show_bottom_panel: bool,

    right_panel: right_panel::RightPanel,

    dummy_bool: bool,

    filter_state: FilterState,

    /// Commands to run at the end of the frame.
    pub command_sender: CommandSender,
    command_receiver: CommandReceiver,
    latest_cmd: String,

    use_custom_decorations: bool,
}

impl ExampleApp {
    fn new(ctx: egui::Context) -> Self {
        let text_log_rx = re_log::add_log_msg_receiver(re_log::LevelFilter::INFO);

        let tree = egui_tiles::Tree::new_tabs(egui::Id::unique("my_tree"), vec![1, 2, 3]);

        let (command_sender, command_receiver) = command_channel();

        Self {
            notifications: NotificationUi::new(ctx),
            text_log_rx,

            tree,
            modal_handler: Default::default(),
            full_span_modal_handler: Default::default(),

            show_left_panel: true,
            show_right_panel: true,
            show_bottom_panel: true,

            right_panel: right_panel::RightPanel::default(),

            dummy_bool: true,

            filter_state: FilterState::default(),

            command_sender,
            command_receiver,
            latest_cmd: Default::default(),

            use_custom_decorations: re_ui::custom_window_decorations_default(),
        }
    }

    /// Show recent text log messages to the user as toast notifications.
    fn show_text_logs_as_notifications(&mut self) {
        while let Ok(message) = self.text_log_rx.try_recv() {
            self.notifications.add_log(message);
        }
    }
}

impl eframe::App for ExampleApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.custom_window_frame() {
            [0.0; 4] // transparent
        } else {
            [1.0, 0.0, 1.0, 1.0] // Find any background color peaking through that shouldn't
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let tokens = ui.tokens();

        self.show_text_logs_as_notifications();

        self.top_bar(frame, ui);

        let window_frame = self.window_frame_config(ui.ctx());

        let mut show_bottom_panel = self.show_bottom_panel;
        egui::Panel::bottom("bottom_panel")
            .frame(ui.tokens().bottom_panel_frame(window_frame))
            .show_collapsible(ui, &mut show_bottom_panel, |ui| {
                ui.strong("Bottom panel");
            });
        // `show_collapsible` flips the bool when the user drags the panel closed/open:
        self.show_bottom_panel = show_bottom_panel;

        // LEFT PANEL

        // top section closure
        let left_panel_top_section_ui = |ui: &mut egui::Ui| {
            ui.horizontal_centered(|ui| {
                ui.strong("Left bar");

                if ui.button("Log info").clicked() {
                    re_log::info!(
                        "A lot of text on info level.\nA lot of text in fact. So \
                             much that we should ideally be auto-wrapping it at some point, much \
                             earlier than this."
                    );
                }
                if ui.button("Log warn").clicked() {
                    re_log::warn!(
                        "A lot of text on warn level.\nA lot of text in fact."
                    );
                }
                if ui.button("Log error").clicked() {
                    re_log::error!(
                        "A lot of text on error level.\nA lot of text in fact. \
                            So much that we should ideally be auto-wrapping it at some point, much \
                            earlier than this. Lorem ipsum sit dolor amet. Lorem ipsum sit dolor amet. \
                            Lorem ipsum sit dolor amet. Lorem ipsum sit dolor amet. Lorem ipsum sit dolor amet. \
                            Lorem ipsum sit dolor amet."
                    );
                }

                ui.loading_indicator("Example loading indicator");
            });
        };

        // bottom section closure
        let left_panel_bottom_section_ui = |ui: &mut egui::Ui| {
            ui.horizontal(|ui| {
                ui.label("Theme");
                egui::global_theme_preference_buttons(ui);
            });

            ui.horizontal(|ui| {
                ui.label("Toggle switch");
                ui.toggle_switch(8.0, &mut self.dummy_bool, "Dummy toggle");
                ui.help_button(|ui| {
                    ui.label("This some help text.");
                });
            });
            ui.label(format!("Latest command: {}", self.latest_cmd));

            ui.selectable_toggle(|ui| {
                ui.selectable_value(&mut self.dummy_bool, false, "Inactive");
                ui.selectable_value(&mut self.dummy_bool, true, "Active");
            });

            // ---

            if ui.button("Open modal").clicked() {
                self.modal_handler.open();
            }

            self.modal_handler.ui(
                ui.ctx(),
                || re_ui::modal::ModalWrapper::new("Modal window"),
                |ui| ui.label("This is a modal window."),
            );

            // ---

            if ui.button("Open full span modal").clicked() {
                self.full_span_modal_handler.open();
            }

            self.full_span_modal_handler.ui(
                ui.ctx(),
                || re_ui::modal::ModalWrapper::new("Modal window").full_span_content(true),
                |ui| {
                    list_item::list_item_scope(ui, "modal demo", |ui| {
                        for idx in 0..10 {
                            list_item::ListItem::new()
                                .show_flat(ui, list_item::LabelContent::new(format!("Item {idx}")));
                        }
                    });
                },
            );

            // ---

            ui.section_collapsing_header("Data")
                .with_button(
                    ui.small_icon_button_widget(&re_ui::icons::ADD, "Add")
                        .on_menu(|ui| {
                            ui.weak("empty");
                        }),
                )
                .show(ui, |ui| {
                    ui.label("Some data here");
                });
            ui.section_collapsing_header("Blueprint").show(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.label("Some blueprint stuff here, that might be wide.");
                ui.checkbox(&mut self.dummy_bool, "Checkbox");

                ui.collapsing_header("Collapsing header", true, |ui| {
                    ui.label("Some data here");
                    ui.checkbox(&mut self.dummy_bool, "Checkbox");
                });
            });

            //TODO(ab): this demo could be slightly more interesting.
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;

                ui.full_span_separator();
                self.filter_state.section_title_ui(ui, "Filter demo");
                ui.full_span_separator();

                let names = vec![
                    "Andreas", "Antoine", "Clement", "Emil", "Jan", "Jeremy", "Jochen", "Katya",
                    "Moritz", "Niko", "Zeljko",
                ];

                let filter = self.filter_state.filter();
                for name in names {
                    if let Some(mut hierarchy_ranges) = filter.match_path([name]) {
                        let widget_text = format_matching_text(
                            ui.ctx(),
                            name,
                            hierarchy_ranges.remove(0).into_iter().flatten(),
                            &egui::TextStyle::Body,
                            None,
                        );
                        ui.list_item_flat_noninteractive(list_item::LabelContent::new(widget_text));
                    }
                }
            });
        };

        // UI code
        let mut show_left_panel = self.show_left_panel;
        egui::Panel::left("left_panel")
            .default_size(500.0)
            .frame(egui::Frame {
                fill: ui.global_style().visuals.panel_fill,
                ..Default::default()
            })
            .show_collapsible(ui, &mut show_left_panel, |ui| {
                let y_spacing = ui.spacing().item_spacing.y;

                list_item::list_item_scope(ui, "left_panel", |ui| {
                    // revert change by `list_item_scope`
                    ui.spacing_mut().item_spacing.y = y_spacing;
                    egui::Panel::top("left_panel_top_bar")
                        .exact_size(tokens.title_bar_height())
                        .frame(egui::Frame {
                            inner_margin: tokens.panel_margin(),
                            ..Default::default()
                        })
                        .show(ui, left_panel_top_section_ui);
                    ui.selectable_label_with_icon(&icons::ADD, "foo/bar/baz", false);

                    egui::ScrollArea::both()
                        .auto_shrink([false; 2])
                        .show(ui, |ui| {
                            let mut inner_margin = tokens.panel_margin();
                            inner_margin.top = tokens.view_padding();
                            inner_margin.bottom = tokens.view_padding();
                            egui::Frame {
                                inner_margin,
                                ..Default::default()
                            }
                            .show(ui, left_panel_bottom_section_ui);
                        });
                });
            });
        // `show_collapsible` flips the bool when the user drags the panel closed/open:
        self.show_left_panel = show_left_panel;

        // RIGHT PANEL
        //
        // This is the "idiomatic" panel structure for Rerun:
        // - A top-level `SidePanel` without inner margins and which sets the clip rectangle.
        // - Every piece of content (title bar, lists, etc.) are wrapped in a `Frame` with inner
        //   margins set to `ReUi::panel_margins()`. That can be done with `ReUi::panel_content()`.
        // - If/when a scroll area is used, it must be applied without margin and outside of the
        //   `Frame`.
        //
        // This way, the content (titles, etc.) is properly inset and benefits from a properly set
        // full-span scope, without interference from the scroll areas.

        let panel_frame = egui::Frame {
            fill: ui.global_style().visuals.panel_fill,
            ..Default::default()
        };

        let mut show_right_panel = self.show_right_panel;
        egui::Panel::right("right_panel")
            .frame(panel_frame)
            .min_size(0.0)
            .show_collapsible(ui, &mut show_right_panel, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ScrollArea::vertical().show(ui, |ui| {
                    self.right_panel.ui(ui);
                });
            });
        // `show_collapsible` flips the bool when the user drags the panel closed/open:
        self.show_right_panel = show_right_panel;

        egui::CentralPanel::default()
            .frame(egui::Frame {
                fill: ui.global_style().visuals.panel_fill,
                ..Default::default()
            })
            .show(ui, |ui| {
                tabs_ui(ui, &mut self.tree);
            });

        if let Some(cmd) = re_ui::UICommand::listen_for_kb_shortcut(ui) {
            self.command_sender.send_ui(cmd);
        }

        while let Some(cmd) = self.command_receiver.recv() {
            self.latest_cmd = cmd.text().to_owned();

            match cmd {
                UICommand::ZoomInUi => {
                    let mut zoom_factor = ui.zoom_factor();
                    zoom_factor += 0.1;
                    ui.set_zoom_factor(zoom_factor);
                }
                UICommand::ZoomOutUi => {
                    let mut zoom_factor = ui.zoom_factor();
                    zoom_factor -= 0.1;
                    ui.set_zoom_factor(zoom_factor);
                }
                UICommand::ResetUiZoom => {
                    ui.set_zoom_factor(1.0);
                }
                _ => {}
            }
        }
    }
}

impl ExampleApp {
    fn custom_window_frame(&self) -> bool {
        self.use_custom_decorations && !cfg!(target_os = "windows")
    }

    fn window_frame_config(&self, ctx: &egui::Context) -> WindowFrameConfig {
        if self.custom_window_frame() {
            WindowFrameConfig::custom(ctx)
        } else {
            WindowFrameConfig::Native
        }
    }

    fn top_bar(&mut self, frame: &eframe::Frame, ui: &mut egui::Ui) {
        let top_bar_style = ui.top_bar_style(frame, false);

        let window_frame = self.window_frame_config(ui.ctx());

        egui::Panel::top("top_bar")
            .frame(ui.tokens().top_panel_frame(window_frame))
            .exact_size(top_bar_style.height)
            .show(ui, |ui| {
                #[cfg(not(target_arch = "wasm32"))]
                if !self.use_custom_decorations {
                    // Interact with background first, so that buttons in the top bar gets input priority
                    // (last added widget has priority for input).
                    let title_bar_response = ui.interact(
                        ui.max_rect(),
                        ui.make_persistent_id("background"),
                        egui::Sense::click_and_drag(),
                    );
                    if title_bar_response.double_clicked() {
                        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                        ui.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    } else if title_bar_response.drag_started_by(egui::PointerButton::Primary) {
                        ui.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                }

                egui::MenuBar::new().ui(ui, |ui| {
                    ui.set_height(top_bar_style.height);
                    ui.add_space(top_bar_style.indent);

                    ui.menu_button("File", |ui| file_menu(ui, &self.command_sender));

                    self.top_bar_ui(ui);
                });
            });
    }

    fn top_bar_ui(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // From right-to-left:

            if self.use_custom_decorations {
                ui.add_space(8.0);
                ui.native_window_buttons_ui();
                ui.separator();
            } else {
                ui.add_space(16.0);
            }

            ui.medium_icon_toggle_button(
                if self.show_right_panel {
                    &re_ui::icons::RIGHT_PANEL_TOGGLE
                } else {
                    &re_ui::icons::RIGHT_PANEL_TOGGLE_COLLAPSED
                },
                "Selection panel toggle",
                &mut self.show_right_panel,
            );
            ui.medium_icon_toggle_button(
                if self.show_bottom_panel {
                    &re_ui::icons::BOTTOM_PANEL_TOGGLE
                } else {
                    &re_ui::icons::BOTTOM_PANEL_TOGGLE_COLLAPSED
                },
                "Time panel toggle",
                &mut self.show_bottom_panel,
            );
            ui.medium_icon_toggle_button(
                if self.show_left_panel {
                    &re_ui::icons::LEFT_PANEL_TOGGLE
                } else {
                    &re_ui::icons::LEFT_PANEL_TOGGLE_COLLAPSED
                },
                "Blueprint panel toggle",
                &mut self.show_left_panel,
            );

            self.notifications.notification_toggle_button(ui);
        });
    }
}

fn file_menu(ui: &mut egui::Ui, command_sender: &CommandSender) {
    UICommand::OpenFile.menu_button_ui(ui, command_sender);
    UICommand::Quit.menu_button_ui(ui, command_sender);
}

fn tabs_ui(ui: &mut egui::Ui, tree: &mut egui_tiles::Tree<Tab>) {
    tree.ui(&mut MyTileTreeBehavior {}, ui);
}

pub type Tab = i32;

struct MyTileTreeBehavior {}

impl egui_tiles::Behavior<Tab> for MyTileTreeBehavior {
    fn pane_ui(
        &mut self,
        ui: &mut egui::Ui,
        _tile_id: egui_tiles::TileId,
        _pane: &mut Tab,
    ) -> egui_tiles::UiResponse {
        ui.help_button(|ui| {
            ui.label("This some help text.");
        });

        egui::Frame::new().inner_margin(4.0).show(ui, |ui| {
            egui::warn_if_debug_build(ui);
            ui.label("Hover me for a tooltip")
                .on_hover_text("This is a tooltip");

            ui.label("Help").on_hover_ui(|ui| {
                Help::new("Help example")
                    .docs_link("https://rerun.com/docs/reference/types/views/map_view")
                    .control("Pan", "drag")
                    .control(
                        "Zoom",
                        ShortcutText::modifiers_and(ui.os(), Modifiers::COMMAND, "scroll"),
                    )
                    .control("Reset view", "double-click")
                    .ui(ui);
            });

            ui.label(
                egui::RichText::new("Welcome to the ReUi example")
                    .text_style(DesignTokens::heading_1()),
            );

            ui.error_label("This is an example of a long error label.");
            ui.warning_label("This is an example of a long warning label.");
            ui.success_label("This is an example of a long success label.");
            ui.info_label("This is an example of a long info label.");

            ComboBox::from_id_salt("combo_item_example")
                .icon(|ui, rect, visuals, _open| {
                    let rect = Rect::from_center_size(rect.center(), ui.tokens().small_icon_size);
                    icons::COMBO_ARROW
                        .as_image()
                        .tint(visuals.text_color())
                        .paint_at(ui, rect);
                })
                .selected_text("ComboItem Example")
                .popup_style(menu_style())
                .height(300.0)
                .show_ui(ui, |ui| {
                    ui.add(ComboItemHeader::new("Recommended"));

                    ComboItem::new("vertex_normals")
                        .error(Some("Invalid selector".to_owned()))
                        .selected(true)
                        .ui(ui);

                    let mut code = SyntaxHighlightedBuilder::new();
                    code.append_syntax("[")
                        .append_primitive("0.000")
                        .append_syntax(",")
                        .append_primitive("0.000")
                        .append_syntax("]");

                    ui.add(ComboItemHeader::new("Other values"));
                    ComboItem::new("vertex_positions").ui(ui);
                    ComboItem::new("Rerun default")
                        .value(code.into_widget_text(ui.style()))
                        .ui(ui);
                });
        });

        ui.help_button(|ui| {
            ui.label("This some help text.");
        });

        for variant in [TextEditVariant::Filled, TextEditVariant::Outlined] {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().text_edit_width = 200.0;
                for size in [Size::Normal, Size::Small, Size::Tiny] {
                    ui.add(
                        ReTextEdit::singleline(&mut String::new())
                            .size(size)
                            .variant(variant)
                            .hint_text("Focus me!")
                            .prefix(icons::SEARCH),
                    );
                }
            });
        }

        Default::default()
    }

    fn tab_title_for_pane(&mut self, pane: &Tab) -> egui::WidgetText {
        format!("This is tab {pane}").into()
    }

    // Styling:

    fn tab_outline_stroke(
        &self,
        _visuals: &egui::Visuals,
        _tiles: &egui_tiles::Tiles<Tab>,
        _tile_id: egui_tiles::TileId,
        _tab_state: &egui_tiles::TabState,
    ) -> egui::Stroke {
        egui::Stroke::NONE
    }

    /// The height of the bar holding tab titles.
    fn tab_bar_height(&self, style: &egui::Style) -> f32 {
        re_ui::design_tokens_of_visuals(&style.visuals).title_bar_height()
    }

    /// What are the rules for simplifying the tree?
    fn simplification_options(&self) -> egui_tiles::SimplificationOptions {
        egui_tiles::SimplificationOptions {
            all_panes_must_have_tabs: true,
            ..Default::default()
        }
    }
}
