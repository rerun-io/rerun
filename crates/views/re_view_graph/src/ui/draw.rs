use std::sync::Arc;

use egui::epaint::CubicBezierShape;
use egui::{
    Align2, Color32, FontId, FontSelection, Frame, Galley, Painter, Pos2, Rect, Response, RichText,
    Sense, Shape, Stroke, TextWrapMode, Ui, UiBuilder, Vec2, WidgetText,
};
use re_chunk::EntityPath;
use re_data_ui::{DataUi as _, item_ui};
use re_entity_db::InstancePath;
use re_sdk_types::ArrowString;
use re_ui::list_item;
use re_viewer_context::{
    DataResultInteractionAddress, HoverHighlight, InteractionHighlight, Item, SelectionHighlight,
    SystemCommand, SystemCommandSender as _, UiLayout, ViewContext, ViewHighlights, ViewQuery,
};

use crate::graph::{Graph, Node};
use crate::layout::{EdgeGeometry, Layout, PathGeometry};
use crate::visualizers::Label;

pub enum DrawableLabel {
    Circle(CircleLabel),
    Text(TextLabel),
}

impl DrawableLabel {
    pub fn from_label(ui: &Ui, label: &Label) -> Self {
        match label {
            &Label::Circle { radius, color } => Self::circle(radius, color),
            Label::Text { text, color } => Self::text(ui, text, *color),
        }
    }
}

pub struct TextLabel {
    color: Option<Color32>,
    frame: Frame,
    galley: Arc<Galley>,
}

pub struct CircleLabel {
    radius: f32,
    color: Option<Color32>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum LevelOfDetail {
    Full,
    Low,
}

impl LevelOfDetail {
    pub fn from_scaling(scale: f32) -> Self {
        if scale < 0.20 { Self::Low } else { Self::Full }
    }
}

impl DrawableLabel {
    pub fn size(&self) -> Vec2 {
        match self {
            Self::Circle(CircleLabel { radius, .. }) => Vec2::splat(radius * 2.0),
            Self::Text(TextLabel { galley, frame, .. }) => {
                frame.inner_margin.sum() + galley.size() + Vec2::splat(frame.stroke.width * 2.0)
            }
        }
    }

    pub fn circle(radius: f32, color: Option<Color32>) -> Self {
        Self::Circle(CircleLabel { radius, color })
    }

    pub fn implicit_circle(ui: &Ui) -> Self {
        Self::Circle(CircleLabel {
            radius: 4.0,
            color: Some(ui.style().visuals.weak_text_color()),
        })
    }

    pub fn text(ui: &Ui, text: &ArrowString, color: Option<Color32>) -> Self {
        let galley = WidgetText::from(
            RichText::new(text.to_string())
                .color(color.unwrap_or_else(|| ui.style().visuals.text_color())),
        )
        .into_galley(
            ui,
            Some(TextWrapMode::Extend),
            f32::INFINITY,
            FontSelection::Default,
        );

        let frame = Frame::default()
            .inner_margin(Vec2::new(6.0, 4.0))
            .fill(ui.style().visuals.widgets.noninteractive.bg_fill)
            .stroke(Stroke::new(1.0, ui.style().visuals.text_color()));

        Self::Text(TextLabel {
            color,
            frame,
            galley,
        })
    }
}

fn draw_circle_label(
    ui: &mut Ui,
    label: &CircleLabel,
    highlight: InteractionHighlight,
) -> Response {
    let &CircleLabel { radius, color } = label;
    let visuals = &ui.style().visuals.clone();

    let (resp, painter) = ui.allocate_painter(Vec2::splat(radius * 2.0), Sense::hover());
    painter.circle(
        resp.rect.center(),
        radius,
        color.unwrap_or_else(|| ui.style().visuals.text_color()),
        Stroke::NONE,
    );

    if highlight.selection == SelectionHighlight::Selection {
        painter.circle(
            resp.rect.center(),
            radius - 2.0,
            Color32::TRANSPARENT,
            Stroke::new(2.0, visuals.selection.stroke.color),
        );
    } else if highlight.hover == HoverHighlight::Hovered {
        painter.circle(
            resp.rect.center(),
            radius - 2.0,
            Color32::TRANSPARENT,
            Stroke::new(2.0, visuals.widgets.hovered.bg_fill),
        );
    }

    resp
}

fn draw_text_label(ui: &mut Ui, label: &TextLabel, highlight: InteractionHighlight) -> Response {
    let TextLabel { galley, frame, .. } = label;
    let visuals = &ui.style().visuals;

    let bg = match highlight.hover {
        HoverHighlight::None => visuals.widgets.noninteractive.bg_fill,
        HoverHighlight::Hovered => visuals.widgets.hovered.bg_fill,
    };

    let stroke = match highlight.selection {
        SelectionHighlight::Selection => visuals.selection.stroke,
        _ => Stroke::new(1.0, visuals.text_color()),
    };

    frame
        .stroke(stroke)
        .fill(bg)
        .show(ui, |ui| {
            ui.add(egui::Label::new(galley.clone()).selectable(false))
        })
        .inner
}

/// Draw a rectangle to "fake" a label at small scales, where actual text would be unreadable anyways.
fn draw_rect_label(ui: &mut Ui, label: &TextLabel, highlight: InteractionHighlight) -> Response {
    let TextLabel {
        galley,
        frame,
        color,
    } = label;
    let visuals = ui.visuals();

    let bg = match highlight.hover {
        HoverHighlight::None => visuals.widgets.noninteractive.bg_fill,
        HoverHighlight::Hovered => visuals.widgets.hovered.bg_fill,
    };

    let stroke = match highlight.selection {
        SelectionHighlight::Selection => visuals.selection.stroke,
        _ => Stroke::new(1.0, visuals.text_color()),
    };

    // We use `gamma` to correct for the fact that text is not completely solid.
    let fill_color = color
        .unwrap_or_else(|| visuals.text_color())
        .gamma_multiply(0.5);

    frame
        .stroke(stroke)
        .fill(bg)
        .show(ui, |ui| {
            let (resp, painter) = ui.allocate_painter(galley.rect.size(), Sense::click());
            painter.rect_filled(resp.rect, 0.0, fill_color);
            resp
        })
        .inner
}

/// Draws a node at the given position.
fn draw_node(
    ui: &mut Ui,
    center: Pos2,
    node: &DrawableLabel,
    highlight: InteractionHighlight,
    lod: LevelOfDetail,
) -> Response {
    let builder = UiBuilder::new()
        .max_rect(Rect::from_center_size(center, node.size()))
        .sense(Sense::click());

    let mut node_ui = ui.new_child(builder);

    match node {
        DrawableLabel::Circle(label) => draw_circle_label(&mut node_ui, label, highlight),
        DrawableLabel::Text(label) => {
            if lod == LevelOfDetail::Full {
                draw_text_label(&mut node_ui, label, highlight)
            } else {
                draw_rect_label(&mut node_ui, label, highlight)
            }
        }
    };

    node_ui.response()
}

/// Helper function to draw an arrow at the end of the edge
fn draw_arrow(painter: &Painter, tip: Pos2, direction: Vec2, color: Color32) {
    let arrow_size = 10.0; // Adjust size as needed
    let perpendicular = Vec2::new(-direction.y, direction.x) * 0.5 * arrow_size;

    let p1 = tip - direction * arrow_size + perpendicular;
    let p2 = tip - direction * arrow_size - perpendicular;

    // Draw a filled triangle for the arrow
    painter.add(Shape::convex_polygon(
        vec![tip, p1, p2],
        color,
        Stroke::NONE,
    ));
}

/// Draws an edge between two points, optionally with an arrow at the target point.
pub fn draw_edge(ui: &mut Ui, geometry: &EdgeGeometry, show_arrow: bool) -> Response {
    let fg = ui.style().visuals.text_color();
    let stroke = Stroke::new(1.0, fg);

    let painter = ui.painter();

    match geometry.path {
        PathGeometry::Line { source, target } => {
            painter.line_segment([source, target], stroke);
        }
        PathGeometry::CubicBezier {
            source,
            target,
            control,
        } => {
            painter.add(CubicBezierShape {
                points: [source, control[0], control[1], target],
                closed: false,
                fill: Color32::TRANSPARENT,
                stroke: stroke.into(),
            });
        }
    }

    // Conditionally draw an arrow at the target point
    if show_arrow {
        draw_arrow(
            painter,
            geometry.target_pos(),
            geometry.target_arrow_direction(),
            stroke.color,
        );
    }

    // We can add interactions in the future, for now we simply allocate the
    // rect, so that bounding boxes are computed correctly.
    ui.allocate_rect(geometry.bounding_rect(), Sense::hover())
}

pub fn draw_entity_rect(
    ui: &mut Ui,
    rect: Rect,
    entity_path: &EntityPath,
    highlights: &ViewHighlights,
) -> Response {
    let color = if highlights
        .entity_outline_mask(entity_path.hash())
        .overall
        .is_some()
    {
        ui.global_style().visuals.text_color()
    } else {
        ui.global_style()
            .visuals
            .gray_out(ui.global_style().visuals.text_color())
    };

    let padded = rect.expand(10.0);

    ui.painter().rect(
        padded,
        0.0,
        Color32::TRANSPARENT,
        Stroke::new(1.0, color),
        egui::StrokeKind::Inside,
    );

    ui.painter().text(
        padded.left_top(),
        Align2::LEFT_BOTTOM,
        entity_path.ui_string(),
        FontId {
            size: 12.0,
            family: Default::default(),
        },
        color,
    );

    ui.allocate_rect(rect, Sense::click())
}

/// Draws the graph using the layout.
pub fn draw_graph(
    ui: &mut Ui,
    view_ctx: &ViewContext<'_>,
    graph: &Graph,
    layout: &Layout,
    query: &ViewQuery<'_>,
    lod: LevelOfDetail,
    hover_click_item: &mut Option<(Item, Response)>,
) -> Rect {
    let ctx = view_ctx.viewer_ctx;
    let entity_path = graph.entity();
    let entity_highlights = query.highlights.entity_highlight(entity_path.hash());

    // For now we compute the entity rectangles on the fly.
    let mut current_rect = egui::Rect::NOTHING;

    for (_, geometries) in layout.edges() {
        for geometry in geometries {
            let response = draw_edge(ui, geometry, geometry.target_arrow);
            current_rect = current_rect.union(response.rect);
        }
    }

    for node in graph.nodes() {
        let center = layout.get_node(&node.id()).unwrap_or(Rect::ZERO).center();

        let response = match node {
            Node::Explicit {
                instance,
                visualizer_instruction_id,
                ..
            } => {
                let highlight = entity_highlights
                    .index_highlight(instance.instance_index, *visualizer_instruction_id);
                let response = draw_node(ui, center, node.label(), highlight, lod);

                let instance_path =
                    InstancePath::instance(entity_path.clone(), instance.instance_index);

                view_ctx.show_view_tooltip_for(&response, || {
                    response.clone().on_hover_ui(|ui| {
                        let store_ctx = ctx.active_recording_store_view_context();
                        list_item::list_item_scope(ui, "graph_node_hover", |ui| {
                            item_ui::instance_path_button(
                                &store_ctx,
                                ui,
                                Some(query.view_id),
                                &instance_path,
                            );

                            instance_path.data_ui(&store_ctx, ui, UiLayout::Tooltip);
                        });
                    });
                });

                let address = DataResultInteractionAddress {
                    view_id: query.view_id,
                    instance_path: instance_path.clone(),
                    visualizer: Some(*visualizer_instruction_id),
                };

                // Warning! The order is very important here.
                if response.double_clicked() {
                    // Select the entire entity
                    ctx.command_sender()
                        .send_system(SystemCommand::set_selection(Item::DataResult(
                            address.as_entity_all(),
                        )));
                } else if response.hovered() || response.clicked() {
                    *hover_click_item = Some((Item::DataResult(address), response.clone()));
                }

                response
            }
            Node::Implicit { graph_node, .. } => {
                let response = draw_node(ui, center, node.label(), Default::default(), lod);
                view_ctx.show_view_tooltip_for(&response, || {
                    response.clone().on_hover_text(format!(
                        "Implicit node {} created via a reference in a GraphEdge component",
                        graph_node.as_str(),
                    ));
                });
                response
            }
        };

        current_rect = current_rect.union(response.rect);
    }

    // We only show entity rects if there are multiple entities.
    // For now, these entity rects are not part of the layout, but rather tracked on the fly.
    if layout.num_entities() > 1 {
        for (entity_path, rect) in layout.entities() {
            let resp = draw_entity_rect(ui, *rect, entity_path, &query.highlights);
            current_rect = current_rect.union(resp.rect);
            ctx.handle_select_hover_drag_interactions(
                &resp,
                Item::DataResult(DataResultInteractionAddress::from_entity_path(
                    query.view_id,
                    entity_path.clone(),
                )),
                false,
            );
        }
    }

    current_rect
}
