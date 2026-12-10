use egui::Role;
use egui::class::HasClasses as _;
use egui::{
    CollapsingResponse, Color32, IntoAtoms, Margin, NumExt as _, Rangef, Rect, StrokeKind,
    UiBuilder, WidgetInfo, WidgetText, pos2,
};
use egui::{CornerRadius, emath::GuiRounding as _};

use re_capabilities::MainThreadToken;

use crate::alert::Alert;
use crate::button::{ButtonExt as _, with_hover_icon_button};
use crate::list_item::{self, LabelContent};
use crate::{ContextExt as _, DesignTokens, Icon, Size, Variant, icons};

static FULL_SPAN_TAG: &str = "rerun_full_span";

/// Extra space between the rows of a loading screen.
const LOADING_SCREEN_ROW_SPACING: f32 = 8.0;

pub static RESIZABLE_CONTAINER_TAG: &str = "rerun_resizable_container";

fn error_label_bg_color(fg_color: Color32) -> Color32 {
    fg_color.gamma_multiply(0.35)
}

/// Style the scope for radio buttons.
///
/// Checkboxes get the same fills from [`crate::ReTheme`].
fn set_radio_button_visuals(ui: &mut egui::Ui) {
    let tokens = ui.tokens();
    let widgets = &mut ui.visuals_mut().widgets;
    for (visuals, fill) in [
        (&mut widgets.inactive, tokens.control_fill),
        (&mut widgets.hovered, tokens.control_fill_hovered),
        (&mut widgets.active, tokens.control_fill_pressed),
        (&mut widgets.open, tokens.control_fill_hovered),
    ] {
        visuals.expansion = 0.0;
        visuals.bg_fill = fill;
    }
}

/// Rerun custom extensions to [`egui::Ui`].
pub trait UiExt {
    fn ui(&self) -> &egui::Ui;
    fn ui_mut(&mut self) -> &mut egui::Ui;

    /// Call only on the main thread, unless this context is marked as a test.
    /// Test harnesses may run egui on a test thread.
    fn main_thread_token(&self) -> MainThreadToken {
        if self.ui().ctx().is_test() {
            MainThreadToken::i_promise_i_am_only_using_this_for_a_test()
        } else {
            MainThreadToken::i_promise_i_am_on_the_main_thread()
        }
    }

    /// A [`re_async::UiWaker`] that requests a repaint of this ui's context.
    fn ui_waker(&self) -> re_async::UiWaker {
        self.ui().ctx().ui_waker()
    }

    fn tokens(&self) -> &'static DesignTokens {
        crate::design_tokens_of(self.ui().theme())
    }

    /// Current time in seconds
    fn time(&self) -> f64 {
        self.ui().input(|i| i.time)
    }

    #[inline]
    #[track_caller]
    fn sanity_check(&self) {
        // TODO(emilk/egui#7537): add the contents of this function as a callback in egui instead.
        let ui = self.ui();

        if cfg!(debug_assertions)
            && ui.is_tooltip()
            && ui.spacing().tooltip_width + 1000.0 < ui.max_rect().width()
        {
            panic!("DEBUG ASSERT: Huge tooltip: {}", ui.max_rect().size());
        }
    }

    /// Show an animated loading indicator.
    ///
    /// `reason` describes why we are loading. It labels the indicator for screen readers and
    /// tests, and is shown on hover in debug builds, so it must not be empty.
    ///
    /// Only show it while the user is waiting: something is loading, or work is running that the
    /// user waits for. Never while the app is waiting on the user, e.g. for an answer or a
    /// confirmation: then nothing is in progress from the user's point of view.
    ///
    /// This will also cause the UI to re-render every frame,
    /// so only use this when you actually have something loading and expect it to finish!
    #[doc(alias = "spinner")]
    fn loading_indicator(&mut self, reason: &str) -> egui::Response {
        crate::loading_indicator::loading_indicator_ui(self.ui_mut(), reason)
    }

    /// A progress bar, filled to `progress` (`0.0..=1.0`), and `width` wide.
    ///
    /// Put any text next to the bar, not on it: no single text color reads well on both the
    /// filled and the empty part.
    fn progress_bar(&mut self, progress: f32, width: f32) -> egui::Response {
        self.ui_mut()
            .scope(|ui| {
                // egui paints the empty part in `extreme_bg_color`, which in light mode is the
                // color of the panel behind it, so the bar would look like a short pill.
                let visuals = ui.visuals_mut();
                visuals.extreme_bg_color = visuals.widgets.inactive.bg_fill;
                ui.add(egui::ProgressBar::new(progress).desired_width(width))
            })
            .inner
    }

    /// Like [`Self::loading_indicator`], but as tall as one line of text, so a label can take its
    /// place without changing layout.
    ///
    /// `reason` describes why we are loading. It labels the indicator for screen readers and
    /// tests, and is shown on hover in debug builds, so it must not be empty.
    ///
    /// The same rules as for [`Self::loading_indicator`] apply: only while the user is waiting.
    #[doc(alias = "spinner")]
    fn inline_loading_indicator(&mut self, reason: &str) -> egui::Response {
        crate::loading_indicator::inline_loading_indicator_ui(self.ui_mut(), reason)
    }

    /// Small orange "debug only" pill, marking UI that is only present in debug builds.
    #[cfg(debug_assertions)]
    fn debug_only_badge(&mut self) -> egui::Response {
        crate::debug_only::debug_only_badge_ui(self.ui_mut())
    }

    /// Small orange "Experimental" pill, marking a feature as experimental.
    fn experimental_tag(&mut self) -> egui::WidgetAtomResponse {
        let tag = self.experimental_tag_atom();
        egui::WidgetAtom::new(tag).show(self.ui_mut())
    }

    /// The pill of [`Self::experimental_tag`], as an atom to put in another widget.
    fn experimental_tag_atom(&self) -> egui::ContainerAtom<'static> {
        let tokens = self.ui().tokens();
        let alert = &tokens.alert_warning;
        egui::ContainerAtom::new(
            egui::RichText::new("Experimental")
                .small()
                .color(alert.icon),
        )
        .frame(
            egui::Frame::new()
                .fill(alert.fill)
                .corner_radius(tokens.normal_corner_radius())
                .inner_margin(egui::Margin::symmetric(6, 1)),
        )
    }

    /// Shows a success label with a large border.
    ///
    /// If the text has a details section (see [`re_error::StructuredError`]), the details are
    /// shown on hover instead of inline.
    ///
    /// If you don't want a border, use [`crate::ContextExt::success_text`].
    fn success_label(&mut self, success_text: impl Into<String>) -> egui::Response {
        let text = re_error::StructuredError::parse(success_text.into());
        let details = text.details_joined();
        Alert::success().show_text(self.ui_mut(), text.summary, details)
    }

    /// Shows an info label with a large border.
    ///
    /// If the text has a details section (see [`re_error::StructuredError`]), the details are
    /// shown on hover instead of inline.
    fn info_label(&mut self, info_text: impl Into<String>) -> egui::Response {
        let text = re_error::StructuredError::parse(info_text.into());
        let details = text.details_joined();
        Alert::info().show_text(self.ui_mut(), text.summary, details)
    }

    /// Shows a warning label with a large border.
    ///
    /// If the text has a details section (see [`re_error::StructuredError`]), the details are
    /// shown on hover instead of inline.
    ///
    /// If you don't want a border, use [`crate::ContextExt::warning_text`].
    fn warning_label(&mut self, warning_text: impl Into<String>) -> egui::Response {
        let text = re_error::StructuredError::parse(warning_text.into());
        let details = text.details_joined();
        Alert::warning().show_text(self.ui_mut(), text.summary, details)
    }

    /// Shows a small error label with the given text on hover and copies the text to the clipboard on click with a large border.
    ///
    /// This has a large border! If you don't want a border, use [`crate::ContextExt::error_text`].
    fn error_with_details_on_hover(&mut self, error_text: impl Into<String>) -> egui::Response {
        Alert::error().show_text(self.ui_mut(), "Error", Some(error_text.into()))
    }

    fn error_label_background_color(&self) -> egui::Color32 {
        error_label_bg_color(self.ui().style().visuals.error_fg_color)
    }

    /// Shows the summary of an error, with its details (see [`re_error::StructuredError`]) in a
    /// collapsed "Details" section.
    ///
    /// Both are selectable, so they can be copied.
    fn structured_error_ui(&mut self, error: &re_error::StructuredError) {
        let re_error::StructuredError { summary, details } = error;
        let ui = self.ui_mut();
        ui.add(egui::Label::new(summary).wrap().selectable(true));
        if !details.is_empty() {
            ui.collapsing_header("Details", false, |ui| {
                for detail in details {
                    ui.add(
                        egui::Label::new(egui::RichText::new(detail).monospace().weak())
                            .wrap()
                            .selectable(true),
                    );
                }
            });
        }
    }

    /// Shows an error label with the entire error text and copies the text to the clipboard on click.
    ///
    /// If the text has a details section (see [`re_error::StructuredError`]), the details are
    /// shown on hover instead of inline.
    ///
    /// Use this only if the error message is short, or you have a lot of room.
    /// Otherwise, use [`Self::error_with_details_on_hover`].
    ///
    /// This has a large border! If you don't want a border, use [`crate::ContextExt::error_text`].
    fn error_label(&mut self, error_text: impl Into<String>) -> egui::Response {
        let text = re_error::StructuredError::parse(error_text.into());
        let details = text.details_joined();
        Alert::error().show_text(self.ui_mut(), text.summary, details)
    }

    /// The `alt_text` will be used for accessibility (e.g. read by screen readers),
    /// and is also how we can query the button in tests.
    fn small_icon_button(&mut self, icon: &Icon, alt_text: impl Into<String>) -> egui::Response {
        let widget = self.small_icon_button_widget(icon, alt_text);
        self.ui_mut().add(widget)
    }

    /// The `alt_text` will be used for accessibility (e.g. read by screen readers),
    /// and is also how we can query the button in tests.
    fn small_icon_button_widget<'a>(
        &self,
        icon: &'a Icon,
        alt_text: impl Into<String>,
    ) -> egui::Button<'a> {
        egui::Button::opt_image_and_text(
            Some(
                icon.as_image()
                    .fit_to_exact_size(self.tokens().small_icon_size)
                    .alt_text(alt_text),
            ),
            None,
        )
        .icon_button()
    }

    /// A button showing an image you styled yourself, e.g. resized or tinted.
    ///
    /// Reach for [`Self::small_icon_button`] or [`crate::ButtonExt::icon`] where a plain icon
    /// will do; this is the escape hatch that still guarantees an accessible name.
    ///
    /// `alt_text` is the button's accessible name: what a screen reader announces, what
    /// `Harness::get_by_label` finds, and the only thing the MCP UI tools can search an icon
    /// button by.
    fn image_button_widget<'a>(
        &self,
        image: egui::Image<'a>,
        alt_text: impl Into<String>,
    ) -> egui::Button<'a> {
        egui::Button::opt_image_and_text(Some(image.alt_text(alt_text)), None)
    }

    /// Adds a non-interactive, optionally tinted small icon.
    ///
    /// Uses [`DesignTokens::small_icon_size`]. Returns the rect where the icon was painted.
    ///
    /// If `tint` is `None`, the icon will be tinted with the current text color to ensure
    /// it's visible in both light and dark themes.
    fn small_icon(&mut self, icon: &Icon, tint: Option<egui::Color32>) -> egui::Rect {
        let ui = self.ui_mut();
        let (_, rect) = ui.allocate_space(ui.tokens().small_icon_size);
        let tint = tint.unwrap_or_else(|| ui.visuals().text_color());
        let image = icon.as_image().tint(tint);
        image.paint_at(ui, rect);

        rect
    }

    /// An icon button that toggles `selected`, with a bright icon while it is on.
    fn medium_icon_toggle_button(
        &mut self,
        icon: &Icon,
        alt_text: impl Into<String>,
        selected: &mut bool,
    ) -> egui::Response {
        let size_points = egui::Vec2::splat(15.0); // TODO(emilk): get from design tokens

        let tokens = self.tokens();
        let tint = if *selected {
            tokens.text_strong
        } else {
            tokens.text_default
        };
        let alt_text = alt_text.into();
        let mut response = self.ui_mut().add(
            egui::Button::new(
                icon.as_image()
                    .fit_to_exact_size(size_points)
                    .alt_text(alt_text.clone())
                    .tint(tint),
            )
            .icon_button()
            // The tint is what shows whether the toggle is on.
            .image_tint_follows_text_color(false),
        );
        if response.clicked() {
            *selected = !*selected;
            response.mark_changed();
        }
        response
            .widget_info(|| WidgetInfo::selected(Role::Button, true, *selected, alt_text.clone()));
        response
    }

    /// An icon-only selectable value button, like [`egui::Ui::selectable_value`] but with an icon.
    ///
    /// The `alt_text` is used for accessibility and hover tooltip.
    fn icon_selectable_value<V: PartialEq>(
        &mut self,
        icon: &Icon,
        alt_text: impl Into<String>,
        current_value: &mut V,
        selected_value: V,
    ) -> egui::Response {
        let ui = self.ui_mut();
        let selected = *current_value == selected_value;
        let alt_text = alt_text.into();
        let response = ui
            .add(
                icon.as_button(alt_text.clone())
                    .icon_button()
                    .selected(selected),
            )
            .on_hover_text(&alt_text);
        if response.clicked() {
            *current_value = selected_value;
        }
        response
    }

    fn primary_button<'a>(&mut self, atoms: impl IntoAtoms<'a>) -> egui::Response {
        self.ui_mut()
            .add(egui::Button::new(atoms).primary().size_small())
    }

    fn secondary_button<'a>(&mut self, atoms: impl IntoAtoms<'a>) -> egui::Response {
        self.ui_mut()
            .add(egui::Button::new(atoms).secondary().size_small())
    }

    /// A radio button with Rerun's control fills.
    #[expect(clippy::disallowed_types)]
    fn re_radio<'a>(&mut self, selected: bool, text: impl IntoAtoms<'a>) -> egui::Response {
        self.ui_mut()
            .scope(|ui| {
                set_radio_button_visuals(ui);

                ui.add(egui::RadioButton::new(selected, text))
            })
            .inner
    }

    fn re_radio_value<'a, Value: PartialEq>(
        &mut self,
        current_value: &mut Value,
        alternative: Value,
        text: impl IntoAtoms<'a>,
    ) -> egui::Response {
        let mut response = self.re_radio(*current_value == alternative, text);
        if response.clicked() && *current_value != alternative {
            *current_value = alternative;
            response.mark_changed();
        }
        response
    }

    fn visibility_toggle_button(&mut self, visible: &mut bool) -> egui::Response {
        let mut response = if *visible && self.ui().is_enabled() {
            self.small_icon_button(&icons::VISIBLE, "Make invisible")
        } else {
            self.small_icon_button(&icons::INVISIBLE, "Make visible")
        };
        if response.clicked() {
            response.mark_changed();
            *visible = !*visible;
        }
        response
    }

    /// Create a separator similar to [`egui::Separator`] but with the full span behavior.
    ///
    /// The span is determined using [`crate::UiExt::full_span`]. Contrary to
    /// [`egui::Separator`], this separator allocates a single pixel in height, as spacing is
    /// typically handled by content when full span highlighting is used.
    fn full_span_separator(&mut self) -> egui::Response {
        let ui = self.ui_mut();

        let height = 1.0;

        let available_space = ui.available_size_before_wrap();
        let size = egui::vec2(available_space.x, height);

        let (rect, response) = ui.allocate_at_least(size, egui::Sense::hover());

        if ui.is_rect_visible(response.rect) {
            let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
            let painter = ui.painter();

            painter.hline(
                ui.full_span(),
                rect.center().y.round_to_pixels(painter.pixels_per_point()),
                stroke,
            );
        }

        response
    }

    /// Popup similar to [`egui::Popup::from_response`] but suitable for use with
    /// [`crate::list_item::ListItem`].
    ///
    /// Note that `add_contents` is called within a [`crate::list_item::list_item_scope`].
    fn list_item_popup<R>(
        &self,
        popup_id: egui::Id,
        widget_response: &egui::Response,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> Option<R> {
        let mut ret = None;

        egui::Popup::from_response(widget_response)
            .id(popup_id)
            .frame(egui::Frame::default())
            .open_memory(None)
            .gap(4.0)
            .layout(egui::Layout::top_down_justified(egui::Align::LEFT))
            .show(|ui| {
                ui.set_width(widget_response.rect.width());
                let frame = ui.tokens().popup_frame(ui.style());
                frame.show(ui, |ui| {
                    crate::list_item::list_item_scope(ui, popup_id, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            ret = Some(add_contents(ui));
                        })
                    })
                })
            });

        ret
    }

    /// Name this [`egui::Ui`] as a panel in the accessibility tree.
    ///
    /// Every `Ui` is an anonymous [`Role::GenericContainer`] by default, so
    /// without this a screen reader — or an agent driving the viewer over MCP — sees nothing but a
    /// deep tree of nameless boxes. Naming the regions a user would name (the top bar, the panels,
    /// the viewport) is what gives that tree a shape.
    ///
    /// The name is user-facing: use the same words as the docs and the tooltips.
    fn name_panel(&self, name: &str) {
        self.ui()
            .response()
            .widget_info(|| egui::WidgetInfo::labeled(Role::Pane, true, name));
    }

    // TODO(ab): this used to be used for inner margin, after registering full span range in panels.
    // It's highly likely that all these use are now redundant.
    fn panel_content<R>(&mut self, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
        egui::Frame {
            inner_margin: self.tokens().panel_margin(),
            ..Default::default()
        }
        .show(self.ui_mut(), |ui| add_contents(ui))
        .inner
    }

    /// Static title bar used to separate panels into section.
    ///
    /// Shorthand for [`crate::PanelTitleBar`].
    fn panel_title_bar(&mut self, label: &str, hover_text: Option<&str>) {
        self.panel_title_bar_with_buttons(label, hover_text, |_ui| {});
    }

    /// Static title bar used to separate panels into section, with buttons at its right edge.
    ///
    /// Shorthand for [`crate::PanelTitleBar::show_with_right_buttons`].
    fn panel_title_bar_with_buttons<R>(
        &mut self,
        label: &str,
        hover_text: Option<&str>,
        add_right_buttons: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        let mut title_bar = crate::PanelTitleBar::new(label);
        if let Some(hover_text) = hover_text {
            title_bar = title_bar.hover_text(hover_text);
        }
        title_bar.show_with_right_buttons(self.ui_mut(), add_right_buttons)
    }

    /// Replacement for [`egui::CollapsingHeader`] that respect our style.
    ///
    /// The layout is fine-tuned to fit well in inspector panels (such as Rerun's Selection Panel)
    /// where the collapsing header should align nicely with checkboxes and other controls.
    fn collapsing_header<R>(
        &mut self,
        label: impl Into<WidgetText>,
        default_open: bool,
        add_body: impl FnOnce(&mut egui::Ui) -> R,
    ) -> egui::CollapsingResponse<R> {
        let label = label.into();
        let ui = self.ui_mut();
        let id = ui.make_persistent_id(label.text());
        let button_padding = ui.spacing().button_padding;

        let available = ui.available_rect_before_wrap();
        // TODO(ab): use design token for indent — cannot use the global indent value as we must
        // align with checkbox, etc.
        let indent = 18.0;
        let text_pos = available.min + egui::vec2(indent, 0.0);
        let wrap_width = available.right() - text_pos.x;
        let galley = label.into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            wrap_width,
            egui::TextStyle::Button,
        );
        let text_max_x = text_pos.x + galley.size().x;

        let mut desired_width = text_max_x + button_padding.x - available.left();
        if ui.visuals().collapsing_header_frame {
            desired_width = desired_width.max(available.width()); // fill full width
        }

        let mut desired_size = egui::vec2(desired_width, galley.size().y + 2.0 * button_padding.y);
        desired_size = desired_size.at_least(ui.spacing().interact_size);
        let (_, rect) = ui.allocate_space(desired_size);

        let mut header_response = ui.interact(rect, id, egui::Sense::click());
        header_response.widget_info(|| {
            egui::WidgetInfo::labeled(Role::DisclosureTriangle, ui.is_enabled(), galley.text())
        });
        let text_pos = pos2(
            text_pos.x,
            header_response.rect.center().y - galley.size().y / 2.0,
        );

        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            default_open,
        );
        if header_response.clicked() {
            state.toggle(ui);
            header_response.mark_changed();
        }

        let openness = state.openness(ui.ctx());

        if ui.is_rect_visible(rect) {
            let visuals = ui.style().interact(&header_response);

            {
                let space_around_icon = 3.0;
                let icon_width = ui.spacing().icon_width_inner;

                let icon_rect = egui::Rect::from_center_size(
                    header_response.rect.left_center()
                        + egui::vec2(space_around_icon + icon_width / 2.0, 0.0),
                    egui::Vec2::splat(icon_width),
                );

                let icon_response = header_response.clone().with_new_rect(icon_rect);
                ui.paint_collapsing_triangle(
                    openness,
                    icon_rect.center(),
                    ui.style().interact(&icon_response).fg_stroke.color,
                );
            }

            ui.painter().galley(text_pos, galley, visuals.text_color());
        }

        let ret_response = ui
            .vertical(|ui| {
                ui.spacing_mut().indent = indent;
                state.show_body_indented(&header_response, ui, add_body)
            })
            .inner;

        let (body_response, body_returned) =
            ret_response.map_or((None, None), |r| (Some(r.response), Some(r.inner)));

        CollapsingResponse {
            header_response,
            body_response,
            body_returned,
            openness,
        }
    }

    /// Conditionally collapsing header.
    ///
    /// Display content under a header that is conditionally collapsible. If `collapsing` is `true`,
    /// this is equivalent to [`Self::collapsing_header`]. If `collapsing` is `false`, the content
    /// is displayed under a static, non-collapsible header.
    #[expect(clippy::fn_params_excessive_bools)] // TODO(emilk): remove bool parameters
    fn maybe_collapsing_header<R>(
        &mut self,

        collapsing: bool,
        label: &str,
        default_open: bool,
        add_body: impl FnOnce(&mut egui::Ui) -> R,
    ) -> egui::CollapsingResponse<R> {
        if collapsing {
            self.collapsing_header(label, default_open, add_body)
        } else {
            let response = self.ui_mut().strong(label);
            CollapsingResponse {
                header_response: response,
                body_response: None,
                body_returned: None,
                openness: 1.0,
            }
        }
    }

    /// Paint a collapsing chevron icon.
    ///
    /// Alternative to [`egui::collapsing_header::paint_default_icon`]. The chevron points right
    /// when closed and rotates 90° clockwise when open, with smooth animation.
    fn paint_collapsing_triangle(&self, openness: f32, center: egui::Pos2, color: Color32) {
        use std::f32::consts::TAU;

        let angle = egui::remap(openness, 0.0..=1.0, 0.0..=TAU / 4.0);

        let image = crate::icons::CHEVRON
            .as_image()
            .fit_to_original_size(1.0)
            .tint(color)
            .rotate(angle, egui::vec2(0.5, 0.5));
        let Some(size) = image.load_and_calc_size(self.ui(), egui::Vec2::INFINITY) else {
            return;
        };

        // `chevron.svg` has an even size, with its tip at (+1.5, +0.5) points from the center.
        // With the center snapped to a pixel, the tip lands on a pixel center at 1x
        // (a sharp one-pixel point) both closed and open, and on a pixel corner at 2x
        // (matching the two-pixel-wide stroke).
        let center = center.round_to_pixels(self.ui().pixels_per_point());
        image.paint_at(self.ui(), egui::Rect::from_center_size(center, size));
    }

    /// Workaround for putting a label into a grid at the top left of its row.
    ///
    /// You only need to use this if you expect the right side to have multi-line entries.
    fn grid_left_hand_label(&mut self, label: &str) -> egui::Response {
        self.ui_mut()
            .with_layout(egui::Layout::left_to_right(egui::Align::TOP), |ui| {
                ui.label(label)
            })
            .inner
    }

    /// Two-column grid to be used in selection view.
    ///
    /// Use this when you expect the right column to have multi-line entries.
    fn selection_grid(&self, id: &str) -> egui::Grid {
        // Spread rows a bit to make it easier to see the groupings
        let spacing = egui::vec2(8.0, 16.0);
        egui::Grid::new(id).num_columns(2).spacing(spacing)
    }

    /// Draws a shadow into the given rect with the shadow direction given from dark to light.
    fn draw_shadow_line(&self, rect: Rect, direction: egui::Direction) {
        let color_dark = self.tokens().shadow_gradient_dark_start;
        paint_gradient_rect(self.ui(), rect, direction, color_dark, Color32::TRANSPARENT);
    }

    fn draw_focus_outline(&self, rect: Rect) {
        self.ui().painter().rect_stroke(
            rect,
            4,
            self.tokens().focus_outline_stroke,
            StrokeKind::Inside,
        );
        self.ui().painter().rect_stroke(
            rect,
            4,
            self.tokens().focus_halo_stroke,
            StrokeKind::Outside,
        );
    }

    /// Convenience function to create a [`list_item::list_item_scope`].
    #[inline]
    fn list_item_scope<R>(
        &mut self,
        id_salt: impl egui::AsIdSalt,
        content: impl FnOnce(&mut egui::Ui) -> R,
    ) -> egui::InnerResponse<R> {
        list_item::list_item_scope(self.ui_mut(), id_salt, content)
    }

    /// Convenience function to create a [`list_item::ListItem`].
    fn list_item(&self) -> list_item::ListItem {
        list_item::ListItem::new()
    }

    fn list_item_label(&mut self, text: impl Into<WidgetText>) -> egui::Response {
        self.list_item()
            .interactive(false)
            .show_flat(self.ui_mut(), LabelContent::new(text))
    }

    /// Convenience for adding a flat non-interactive [`list_item::ListItemContent`]
    fn list_item_flat_noninteractive(
        &mut self,
        content: impl list_item::ListItemContent,
    ) -> egui::Response {
        self.list_item()
            .interactive(false)
            .show_flat(self.ui_mut(), content)
    }

    /// Convenience to create a non-interactive, collapsible [`list_item::ListItem`] with just a
    /// label. The children UI is wrapped in a [`list_item::list_item_scope`].
    fn list_item_collapsible_noninteractive_label<R>(
        &mut self,
        label: impl Into<egui::WidgetText>,
        default_open: bool,
        children_ui: impl FnOnce(&mut egui::Ui) -> R,
    ) -> Option<R> {
        let label = label.into();
        let id = self.ui().make_persistent_id(label.text());
        self.list_item()
            .interactive(false)
            .show_hierarchical_with_children(
                self.ui_mut(),
                id,
                default_open,
                list_item::LabelContent::new(label),
                |ui| list_item::list_item_scope(ui, id, children_ui).inner,
            )
            .body_response
            .map(|r| r.inner)
    }

    /// Convenience function to create a [`crate::SectionCollapsingHeader`].
    fn section_collapsing_header<'a>(
        &self,
        label: impl Into<egui::WidgetText>,
    ) -> crate::SectionCollapsingHeader<'a> {
        crate::SectionCollapsingHeader::new(label)
    }

    fn selectable_label_with_icon(
        &mut self,
        icon: &Icon,
        text: impl Into<egui::WidgetText>,
        selected: bool,
    ) -> egui::Response {
        let text = text.into();
        let ui = self.ui_mut();
        let raw_text = text.text().to_owned();

        let button = || {
            egui::Button::new((icon, text.clone()))
                .selected(selected)
                .size(Size::Tiny)
                .variant(Variant::Ghost)
        };

        /// The text character length below which we don't bother showing the copy button.
        const MIN_COPY_LEN: usize = 5;

        if raw_text.chars().count() < MIN_COPY_LEN {
            return button().atom_ui(ui).response;
        }

        let (response, copy_response) = with_hover_icon_button(
            ui,
            egui::Button::icon(icons::COPY, "Copy"),
            button,
            Size::Tiny,
        );
        if copy_response.is_some_and(|resp| resp.clicked()) {
            re_log::info!("Copied {raw_text:?}");
            ui.copy_text(raw_text);
        }
        response.response
    }

    /// Centers the given contents with a loading indicator below them.
    ///
    /// `reason` labels the indicator for screen readers and tests.
    fn loading_screen_ui<R>(
        &mut self,
        reason: &str,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        let ui = self.ui_mut();
        ui.set_min_height(ui.available_height());
        let reason = reason.to_owned();
        ui.center("loading indicator", |ui| {
            ui.vertical_centered(|ui| {
                let inner = add_contents(ui);
                ui.add_space(LOADING_SCREEN_ROW_SPACING);
                // `center` lays us out in a single-row horizontal ui, so there is no height
                // left for the indicator to size itself after.
                ui.allocate_ui(crate::loading_indicator::DEFAULT_SIZE, |ui| {
                    ui.loading_indicator(&reason);
                });
                inner
            })
            .inner
        })
    }

    /// Shows a loading screen or a terminal error for the same operation.
    ///
    /// Returns whether the optional error action was clicked.
    fn loading_screen(
        &mut self,
        header: impl Into<egui::RichText>,
        source: impl Into<egui::RichText>,
        error: Option<&str>,
        error_action: Option<&str>,
    ) -> bool {
        let header = header.into();
        let source = source.into();

        if let Some(error) = error {
            let error = re_error::StructuredError::parse(error);
            let details = error.details_joined();

            // Derive the limit before `center` inserts space based on the previous frame's content
            // size. Using the remaining width inside the closure creates a layout feedback loop.
            let max_width = self.ui().available_width() * 0.75;

            self.ui_mut().center("loading error", |ui| {
                ui.set_max_width(max_width);
                ui.vertical_centered(|ui| {
                    Alert::error().show_text(ui, error.summary, details);
                    error_action.is_some_and(|label| ui.button(label).clicked())
                })
                .inner
            })
        } else {
            // Names the indicator (and is shown on hover in debug builds). Includes the source
            // so it does not collide with the header label right above it.
            let reason = format!("{} {}", header.text(), source.text());
            self.loading_screen_ui(&reason, |ui| {
                ui.label(header.heading().color(ui.style().visuals.weak_text_color()));
                ui.add_space(LOADING_SCREEN_ROW_SPACING);
                ui.strong(source);
            });

            false
        }
    }

    /// Paints a time cursor for indicating the time on a time axis along x.
    fn paint_time_cursor(
        &self,
        painter: &egui::Painter,
        response: Option<&egui::Response>,
        x: f32,
        y: Rangef,
    ) {
        let style = if let Some(response) = response {
            self.ui().visuals().widgets.style(response)
        } else {
            &self.ui().visuals().widgets.inactive
        };
        self.paint_time_cursor_with_style(painter, style, x, y);
    }

    /// Like [`Self::paint_time_cursor`], but with an explicit widget style.
    fn paint_time_cursor_with_style(
        &self,
        painter: &egui::Painter,
        style: &egui::style::WidgetVisuals,
        x: f32,
        y: Rangef,
    ) {
        let Rangef {
            min: y_min,
            max: y_max,
        } = y;

        let stroke = egui::Stroke {
            width: 1.5 * style.fg_stroke.width,
            color: style.fg_stroke.color,
        };

        let w = 10.0;
        let triangle = vec![
            pos2(x - 0.5 * w, y_min), // left top
            pos2(x + 0.5 * w, y_min), // right top
            pos2(x, y_min + w),       // bottom
        ];
        painter.add(egui::Shape::convex_polygon(
            triangle,
            stroke.color,
            egui::Stroke::NONE,
        ));
        painter.vline(x, (y_min + w)..=y_max, stroke);
    }

    /// Draw a bullet (for text lists).
    fn bullet(&mut self, color: Color32) {
        let ui = self.ui_mut();
        static DIAMETER: f32 = 6.0;
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(DIAMETER, DIAMETER), egui::Sense::hover());

        ui.painter().add(egui::epaint::CircleShape {
            center: rect.center(),
            radius: DIAMETER / 2.0,
            fill: color,
            stroke: egui::Stroke::NONE,
        });
    }

    /// Center the content within [`egui::Ui::max_rect()`].
    ///
    /// The `add_contents` closure is executed in the context of a vertical layout.
    fn center<R>(
        &mut self,
        id_salt: impl egui::AsIdSalt,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        // Strategy:
        // - estimate the size allocated by the `add_contents` closure
        // - add space based on the estimated size and `ui.max_size()`
        //
        // The estimation is done by recording the cursor position before and after the closure in
        // nested vertical/horizontal UIs such as for `ui.cursor()` to return the correct info.

        #[derive(Clone, Copy)]
        struct TextSize(egui::Vec2);

        let ui = self.ui_mut();
        let id = ui.make_persistent_id(id_salt);

        let text_size: Option<TextSize> = ui.data(|reader| reader.get_temp(id));

        if text_size.is_none() {
            // The first pass measures the content. Rerun it with the measurement so the displayed
            // frame is centered.
            ui.ctx().request_discard("UiExt::center is measuring");
        }

        // ensure the current ui has a vertical orientation so the space we add is in the correct
        // direction
        ui.vertical(|ui| {
            if let Some(text_size) = text_size {
                ui.add_space(ui.available_height() / 2.0 - text_size.0.y / 2.0);
            }

            ui.horizontal(|ui| {
                if let Some(text_size) = text_size {
                    ui.add_space(ui.available_width() / 2.0 - text_size.0.x / 2.0);
                }

                let starting_pos = ui.cursor().min;
                let (result, end_y) = ui
                    .vertical(|ui| (add_contents(ui), ui.cursor().min.y))
                    .inner;

                let end_pos = egui::pos2(ui.cursor().min.x, end_y);
                ui.data_mut(|writer| writer.insert_temp(id, TextSize(end_pos - starting_pos)));

                result
            })
            .inner
        })
        .inner
    }

    /// Binary toggle switch.
    ///
    /// A small on/off switch. `label` names it in the accessibility tree.
    ///
    /// Adapted from `egui_demo_lib/src/demo/toggle_switch.rs`
    fn toggle_switch(&mut self, height: f32, on: &mut bool, label: &str) -> egui::Response {
        let ui = self.ui_mut();
        let width = (height / 2. * 3.).ceil();
        let size = egui::vec2(width, height); // 12x7 in figma, but 12x8 looks _much_ better in epaint

        let (interact_rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());

        let visual_rect = egui::Align2::CENTER_CENTER.align_size_within_rect(size, interact_rect);

        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, label)
        });

        if ui.is_rect_visible(visual_rect) {
            let how_on = ui.animate_bool(response.id, *on);
            let visuals = ui.style().interact(&response);
            let expanded_rect = visual_rect.expand(visuals.expansion);
            let fg_fill_off = visuals.bg_fill;
            let fg_fill_on = ui.visuals().selection.bg_fill;
            let fg_fill = fg_fill_off.lerp_to_gamma(fg_fill_on, how_on);
            let bg_fill_off = visuals.text_color();

            let corner_radius = 0.5 * expanded_rect.height();
            ui.painter()
                .rect_filled(expanded_rect, corner_radius, bg_fill_off);
            let circle_x = egui::lerp(
                (expanded_rect.left() + corner_radius)..=(expanded_rect.right() - corner_radius),
                how_on,
            );

            let circle_center = egui::pos2(circle_x, expanded_rect.center().y);
            let circle_radius_off = 0.3 * expanded_rect.height();
            let circle_radius_on = 0.35 * expanded_rect.height();
            ui.painter().circle_filled(
                circle_center,
                egui::lerp(circle_radius_off..=circle_radius_on, how_on),
                fg_fill,
            );
        }

        response
    }

    /// A menu item with a checkbox on its right.
    ///
    /// The checkbox lines up with the values and submenu arrows of the menu items around it.
    /// Clicking anywhere on the item toggles `checked`.
    fn checkbox_menu_item<'a>(
        &mut self,
        checked: &mut bool,
        atoms: impl egui::IntoAtoms<'a>,
    ) -> egui::Response {
        let ui = self.ui_mut();
        let checkbox_id = egui::IdSalt::new("checkbox");
        // A checkbox is as tall as a row, with its box centered in it.
        let checkbox_size = egui::vec2(ui.spacing().icon_width, ui.spacing().interact_size.y);

        let atom_response = egui::Button::new(atoms)
            .right_text(egui::Atom::custom(checkbox_id, checkbox_size))
            .atom_ui(ui);
        let mut response = atom_response.response.clone();

        let checkbox_clicked = atom_response.rect(checkbox_id).is_some_and(|rect| {
            let mut value = *checked;
            ui.put(rect, egui::Checkbox::without_text(&mut value))
                .labelled_by(response.id)
                .clicked()
        });

        if response.clicked() || checkbox_clicked {
            *checked = !*checked;
            response.mark_changed();
        }

        response
    }

    /// Helper for adding a list-item hyperlink.
    ///
    /// By default, the url is open in the same tab or a new tab based on the mouse button and
    /// modifiers, as per usual in browsers. If `always_new_tab` is `true`, then the url is opened
    /// in a new tab regardless.
    ///
    /// NOTE: for most kinds of URL, the `always_new_tab` is indirectly overridden to `true` by
    /// `re_viewer::app::route_ui::check_for_clicked_hyperlinks()`, unless the URL is
    /// special-cased by that function (e.g. `rerun://` URLs).
    fn re_hyperlink(
        &mut self,
        text: impl Into<egui::WidgetText>,
        url: impl Into<String>,
        always_new_tab: bool,
    ) -> egui::Response {
        hyperlink(
            self.ui_mut(),
            text,
            url,
            always_new_tab,
            HyperlinkPlacement::OnItsOwn,
        )
    }

    /// Like [`Self::re_hyperlink`], for a link inside running text.
    ///
    /// The link is blue, with the icon after the text, and always opens in a new tab.
    /// Use it only inside running text; every other link keeps the text color.
    fn re_inline_hyperlink(
        &mut self,
        text: impl Into<egui::WidgetText>,
        url: impl Into<String>,
    ) -> egui::Response {
        hyperlink(self.ui_mut(), text, url, true, HyperlinkPlacement::InText)
    }

    /// Show some close/maximize/minimize buttons for the native window.
    ///
    /// Assumes it is in a right-to-left layout.
    ///
    /// Use with the custom drawn compact title bar.
    #[cfg(not(target_arch = "wasm32"))]
    fn native_window_buttons_ui(&mut self) {
        use egui::{ViewportCommand, vec2};

        let ui = self.ui_mut();
        let old_item_spacing_x = ui.spacing().item_spacing.x;
        ui.spacing_mut().item_spacing.x = 0.0;

        #[derive(Clone, Copy)]
        enum WindowButtonKind {
            Close,
            Restore,
            Maximize,
            Minimize,
        }

        fn window_button(
            ui: &mut egui::Ui,
            kind: WindowButtonKind,
            tooltip: &'static str,
            close_button: bool,
        ) -> egui::Response {
            let is_windows = ui.os() == egui::os::OperatingSystem::Windows;
            let width = if close_button { 48.0 } else { 42.0 };
            let (rect, response) =
                ui.allocate_exact_size(vec2(width, ui.available_height()), egui::Sense::click());

            let mut icon_color = if response.hovered() && close_button {
                egui::Color32::WHITE
            } else {
                ui.visuals().strong_text_color()
            };

            // Disable icons if the window is not in focus.
            if !ui.input(|i| i.viewport().focused.unwrap_or(i.focused)) {
                icon_color = ui.visuals().disable(icon_color);
            }

            if response.hovered() {
                let fill = if close_button && is_windows {
                    ui.tokens().windows_close_button_hover_color
                } else {
                    ui.visuals().widgets.hovered.weak_bg_fill
                };

                // On non-Windows platforms, we do the rounding ourselves, so we have to adhere to it.
                // (On Windows enabling this rounding would be ever so slightly off)
                let corner_radius = if close_button && !is_windows {
                    let is_window_maximized =
                        ui.ctx().input(|i| i.viewport().maximized == Some(true));
                    CornerRadius {
                        ne: ui.tokens().native_window_corner_radius(is_window_maximized),
                        ..Default::default()
                    }
                } else {
                    CornerRadius::ZERO
                };

                ui.painter().rect_filled(rect, corner_radius, fill);
            }

            let chrome_icon = match kind {
                WindowButtonKind::Close => &icons::CHROME_CLOSE,
                WindowButtonKind::Restore => &icons::CHROME_RESTORE,
                WindowButtonKind::Maximize => &icons::CHROME_MAXIMIZE,
                WindowButtonKind::Minimize => &icons::CHROME_MINIMIZE,
            };
            let icon_rect = egui::Rect::from_center_size(rect.center(), vec2(10.0, 10.0));
            chrome_icon
                .as_image()
                .tint(icon_color)
                .paint_at(ui, icon_rect);

            response.on_hover_text_at_pointer(tooltip)
        }

        if window_button(ui, WindowButtonKind::Close, "Close the window", true).clicked() {
            ui.send_viewport_cmd(ViewportCommand::Close);
        }

        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        if maximized {
            if window_button(ui, WindowButtonKind::Restore, "Restore window", false).clicked() {
                ui.send_viewport_cmd(ViewportCommand::Maximized(false));
            }
        } else if window_button(ui, WindowButtonKind::Maximize, "Maximize window", false).clicked()
        {
            ui.send_viewport_cmd(ViewportCommand::Maximized(true));
        }

        if window_button(ui, WindowButtonKind::Minimize, "Minimize the window", false).clicked() {
            ui.send_viewport_cmd(ViewportCommand::Minimized(true));
        }

        ui.spacing_mut().item_spacing.x = old_item_spacing_x;
    }

    /// Shows a `?` help button that will show a help UI when clicked or hovered.
    fn help_button(&mut self, help_ui: impl FnOnce(&mut egui::Ui)) -> egui::Response {
        let mut help_ui: Option<_> = Some(help_ui);

        let ui = self.ui_mut();

        let has_shown_help_id = egui::Id::unique("has_shown_help");

        let mut show_help = |ui: &mut egui::Ui| {
            if let Some(help_ui) = help_ui.take() {
                help_ui(ui);
                let is_first_time = ui.data_mut(|d| {
                    !std::mem::replace(d.get_persisted_mut_or_default(has_shown_help_id), true)
                });
                if is_first_time {
                    re_analytics::record(|| re_analytics::event::HelpButtonFirstClicked {});
                }
            }
        };

        ui.scope(|ui| {
            let menu_button = egui::containers::menu::MenuButton::from_button(
                ui.small_icon_button_widget(&icons::HELP, "Help"),
            );

            let button_response = menu_button.ui(ui, &mut show_help).0;
            button_response.on_hover_ui(show_help)
        })
        .inner
    }

    /// Paints a discovery dot on a button, if [`crate::discovery`] says it is this feature's turn.
    ///
    /// `already_discovered` is whether the user has already used the feature,
    /// in which case no dot is shown.
    fn maybe_paint_discovery_dot(
        &self,
        button_rect: egui::Rect,
        feature: crate::discovery::Feature,
        already_discovered: bool,
    ) {
        if crate::discovery::claim_dot(self.ui().ctx(), feature, already_discovered) {
            self.paint_button_dot(button_rect, self.tokens().attention_dot_color);
        }
    }

    /// Paints a small status dot in the top-right corner of a button.
    ///
    /// Use [`DesignTokens::attention_dot_color`] to mark something new,
    /// e.g. a feature the user has not discovered yet.
    fn paint_button_dot(&self, button_rect: egui::Rect, color: egui::Color32) {
        let radius = self.tokens().status_dot_radius();
        let center = button_rect.right_top() + egui::vec2(-radius, radius);
        self.ui().painter().circle_filled(center, radius, color);
    }

    /// Show some markdown.
    ///
    /// The layout is cached under an automatic id, which changes when a widget before it
    /// appears or disappears. Use [`Self::markdown_ui_with_id`] for long or streaming markdown.
    fn markdown_ui(&mut self, markdown: &str) {
        let ui = self.ui_mut();
        let id = ui.next_auto_id();
        ui.skip_ahead_auto_ids(1);
        ui.markdown_ui_with_id(id, markdown);
    }

    /// Show some markdown, with its layout cached under `id`.
    fn markdown_ui_with_id(&mut self, id: egui::Id, markdown: &str) {
        let ui = self.ui_mut();
        crate::show_markdown_label(ui, crate::markdown_label(id, markdown));
    }

    /// A drop-down menu with a list of options.
    ///
    /// Designed for use with [`list_item`] content.
    ///
    /// Use this instead of using [`egui::ComboBox`] directly.
    fn drop_down_menu(
        &mut self,
        id_salt: impl egui::AsIdSalt,
        selected_text: impl Into<egui::WidgetText>,
        content: impl FnOnce(&mut egui::Ui),
    ) -> egui::Response {
        // TODO(emilk): make the button itself a `ListItem2`
        let response = egui::ComboBox::from_id_salt(id_salt)
            .selected_text(selected_text)
            .show_ui(self.ui_mut(), |ui| {
                list_item::list_item_scope(ui, "inner_scope", |ui| {
                    content(ui);
                });
            });
        response.response
    }

    /// Declare that the user can make this content wider, e.g. by dragging a splitter.
    ///
    /// List items inside truncate long values to the width they are given, instead of asking for
    /// the width their content wants.
    fn resizable_container_scope<R>(&mut self, content: impl FnOnce(&mut egui::Ui) -> R) -> R {
        self.ui_mut()
            .scope_builder(
                egui::UiBuilder::new().ui_stack_info(
                    egui::UiStackInfo::default().with_tag_value(RESIZABLE_CONTAINER_TAG, true),
                ),
                content,
            )
            .inner
    }

    /// Use the provided range as full span for the nested content.
    ///
    /// See [`Self::full_span`] for details.
    fn full_span_scope<R>(
        &mut self,
        span: impl Into<egui::Rangef>,
        content: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        self.ui_mut()
            .scope_builder(
                egui::UiBuilder::new().ui_stack_info(
                    egui::UiStackInfo::default().with_tag_value(FULL_SPAN_TAG, span.into()),
                ),
                content,
            )
            .inner
    }

    /// Retrieve the current full-span scope.
    ///
    /// By default, this method uses a heuristics to identify which parent `Ui`'s boundary should be
    /// used (e.g. top-level panel, tooltip, etc.). Use [`Self::full_span_scope`] to set a specific
    /// range as full span.
    fn full_span(&self) -> egui::Rangef {
        for node in self.ui().stack().iter() {
            if let Some(span) = node.tags().get_downcast(FULL_SPAN_TAG) {
                return *span;
            }

            if node.has_visible_frame()
                || node.is_area_ui()
                || node.is_panel_ui()
                || node.is_root_ui()
            {
                return (node.max_rect + node.frame().inner_margin).x_range();
            }
        }

        // should never happen
        egui::Rangef::EVERYTHING
    }

    /// Style [`egui::Ui::selectable_value`]s and friends into a horizontal, toggle-like widget.
    ///
    /// # Example
    ///
    /// ```
    /// # egui::__run_test_ui(|ui| {
    /// # use re_ui::UiExt as _;
    /// let mut flag = false;
    /// ui.selectable_toggle(|ui| {
    ///     ui.selectable_value(&mut flag, false, "Inactive");
    ///     ui.selectable_value(&mut flag, true, "Active");
    /// });
    /// # });
    /// ```
    fn selectable_toggle<R>(
        &mut self,
        content: impl FnOnce(&mut egui::Ui) -> R,
    ) -> egui::InnerResponse<R> {
        let ui = self.ui_mut();

        let margin = 3;

        egui::Frame {
            inner_margin: Margin::same(margin),
            stroke: ui.visuals().widgets.noninteractive.bg_stroke,
            corner_radius: ui.visuals().widgets.hovered.corner_radius
                + CornerRadius::same(margin as _),
            ..Default::default()
        }
        .show(ui, |ui| {
            // The active segment is a neutral pill, not an accent-blue one: the frame around the
            // group is what says these buttons belong together, so the accent would read as one
            // odd button rather than as the current choice. The segments are built by the caller,
            // so the classes go on the `Ui` they sit in and they inherit them, including a size
            // that keeps the segments the same wherever the toggle is placed.
            ui.scope_builder(
                UiBuilder::new()
                    .with_class(crate::theme::class::SELECTED_NEUTRAL)
                    .with_class(Size::Tiny.class_name()),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;

                    // `ui.horizontal` makes its row `interact_size.y` tall. The row is as tall as
                    // the segments, so the toggle is centered in a centered layout.
                    ui.spacing_mut().interact_size.y = Size::Tiny.height();

                    ui.horizontal(content).inner
                },
            )
            .inner
        })
    }

    /// Set [`egui::Style::wrap_mode`] to [`egui::TextWrapMode::Truncate`], unless this is a sizing
    /// pass, in which case it is set to [`egui::TextWrapMode::Extend`].
    fn set_truncate_style(&mut self) {
        let ui = self.ui_mut();
        if ui.is_sizing_pass() {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        } else {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        }
    }

    /// Display some UI that may optionally include extras (see [`crate::ContextExt::show_extras`]).
    ///
    /// This assumes that the content will change based on whether extras are shown or not, so it
    /// takes care of triggering a sizing pass and repaint as required.
    ///
    /// The closure is passed a `bool` indicating whether extras are shown or not.
    fn with_optional_extras<R>(&mut self, content: impl FnOnce(&mut egui::Ui, bool) -> R) -> R {
        let ui = self.ui_mut();

        let show_extras = ui.show_extras();

        let content_changed = ui.data_mut(|data| {
            let stored_show_extras = data.get_temp_mut_or_insert_with(
                ui.make_persistent_id("__stored_show_extra__"),
                || show_extras,
            );
            if *stored_show_extras == show_extras {
                false
            } else {
                *stored_show_extras = show_extras;
                true
            }
        });

        let mut builder = egui::UiBuilder::new();
        if content_changed {
            builder = builder.sizing_pass();
            ui.request_repaint();
        }

        ui.scope_builder(builder, |ui| content(ui, show_extras))
            .inner
    }

    /// Menu item with an icon and text.
    fn icon_and_text_menu_item(
        &mut self,
        icon: &Icon,
        text: impl Into<WidgetText>,
    ) -> egui::Response {
        let ui = self.ui_mut();
        let tokens = ui.tokens();
        ui.add(egui::Button::image_and_text(
            icon.as_image()
                .tint(tokens.label_button_icon_color)
                .fit_to_exact_size(tokens.small_icon_size),
            text,
        ))
    }

    /// Show `contents` as one wrapping unit inside a [`egui::Ui::horizontal_wrapped`] layout.
    ///
    /// Don't use too many of these in the same layout, as it could take a frame per row and wrap
    /// unit to settle.
    fn wrap_unit<R>(
        &mut self,
        contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> egui::InnerResponse<R> {
        let ui = self.ui_mut();

        let id = ui.next_auto_id();
        let last_width = ui.read_response(id).map(|response| response.rect.width());
        let available = ui.available_rect_before_wrap().width();

        // Only break a row that already has something on it: `end_row` moves
        // down by one row height even on an empty row, which would leave a
        // blank row above the contents.
        let row_has_content = available < ui.max_rect().width() - 0.5;

        if row_has_content && last_width.is_some_and(|width| available < width) {
            ui.end_row();
        }

        let layout = ui.layout().with_main_wrap(false);
        let response = ui.scope_builder(UiBuilder::new().scope_id(id).layout(layout), contents);

        // The contents have a width we did not know about when we placed them.
        // Ask for one more pass, so the next one puts them on the correct row.
        let width = response.response.rect.width();
        if last_width.is_none_or(|last_width| 0.5 < (last_width - width).abs()) {
            ui.request_discard("wrap_unit width changed");
        }

        response
    }
}

#[derive(Clone, Copy)]
enum HyperlinkPlacement {
    /// The link stands on its own, in the text color.
    OnItsOwn,

    /// The link is inside running text, see [`UiExt::re_inline_hyperlink`].
    InText,
}

fn hyperlink(
    ui: &mut egui::Ui,
    text: impl Into<egui::WidgetText>,
    url: impl Into<String>,
    always_new_tab: bool,
    placement: HyperlinkPlacement,
) -> egui::Response {
    let tokens = ui.tokens();

    // At the top of [`Ui::data_label_impl`] we make assumptions on the spacing and
    // icon size of re_hyperlink, if we adjust this we need to check if the workaround still works
    let button = match placement {
        HyperlinkPlacement::OnItsOwn => {
            crate::icons::EXTERNAL_LINK.as_button_with_label(tokens, text)
        }
        HyperlinkPlacement::InText => {
            let color = tokens.inline_link_color;
            egui::Button::new((
                text.into().color(color),
                crate::icons::EXTERNAL_LINK.as_image().tint(color),
            ))
            // As tall as the text around it, so it stays on the line of text.
            .size(Size::custom(0.0))
            // A link wrapping inside itself would cover two rows, cutting off the text after it.
            // Unwrapped, a wrapping layout moves it to the next row whole.
            .wrap_mode(egui::TextWrapMode::Extend)
        }
    };

    // Set on `ui` itself, not in a child scope: a scope is laid out before its size is known, so a
    // wrapping layout could not move the link to the next row.
    let button_frame = std::mem::replace(&mut ui.visuals_mut().button_frame, false);
    let response = ui.add(button);
    ui.visuals_mut().button_frame = button_frame;
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);

    if response.clicked_with_open_in_background() {
        ui.open_url(egui::OpenUrl::new_tab(url.into()));
    } else if response.clicked() {
        ui.open_url(egui::OpenUrl {
            url: url.into(),
            new_tab: always_new_tab || ui.input(|i| i.modifiers.any()),
        });
    }

    response
}

/// Paints a gradient rectangle that transitions from `color_from` to `color_to`
/// along the given `direction`.
///
/// For example, `Direction::TopDown` paints `color_from` at the top edge fading
/// to `color_to` at the bottom edge.
fn paint_gradient_rect(
    ui: &egui::Ui,
    rect: Rect,
    direction: egui::Direction,
    color_from: Color32,
    color_to: Color32,
) {
    use egui::epaint::Vertex;

    let (left_top, right_top, left_bottom, right_bottom) = match direction {
        egui::Direction::TopDown => (color_from, color_from, color_to, color_to),
        egui::Direction::BottomUp => (color_to, color_to, color_from, color_from),
        egui::Direction::LeftToRight => (color_from, color_to, color_from, color_to),
        egui::Direction::RightToLeft => (color_to, color_from, color_to, color_from),
    };

    let mesh = egui::Mesh {
        indices: vec![0, 1, 2, 2, 1, 3],
        vertices: vec![
            Vertex {
                pos: rect.left_top(),
                uv: egui::epaint::WHITE_UV,
                color: left_top,
            },
            Vertex {
                pos: rect.right_top(),
                uv: egui::epaint::WHITE_UV,
                color: right_top,
            },
            Vertex {
                pos: rect.left_bottom(),
                uv: egui::epaint::WHITE_UV,
                color: left_bottom,
            },
            Vertex {
                pos: rect.right_bottom(),
                uv: egui::epaint::WHITE_UV,
                color: right_bottom,
            },
        ],
        texture_id: Default::default(),
    };
    ui.painter().add(mesh);
}

impl UiExt for egui::Ui {
    #[inline]
    fn ui(&self) -> &egui::Ui {
        self
    }

    #[inline]
    fn ui_mut(&mut self) -> &mut egui::Ui {
        self
    }
}
