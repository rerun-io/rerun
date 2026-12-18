use re_renderer::renderer;
use re_sdk_types::blueprint::archetypes::Background;
use re_sdk_types::blueprint::components::BackgroundKind;
use re_sdk_types::components::Color;
use re_viewer_context::{ViewContext, ViewSystemExecutionError};
use re_viewport_blueprint::ViewProperty;

/// How a spatial view draws its background, from the view's [`Background`] property.
pub struct ViewBackground {
    /// Drawn behind the scene, if any.
    pub draw_data: Option<re_renderer::QueueableDrawData>,

    /// The color the view is cleared to.
    pub clear_color: re_renderer::Rgba,

    /// Whether the background is bright, see [`re_ui::is_bright`].
    ///
    /// Hover and selection outlines depend on this.
    pub is_bright: bool,

    /// A color with good contrast on the background: black on a bright background, white on a dark one.
    pub outline_color: egui::Color32,
}

impl ViewBackground {
    pub fn new(ctx: &ViewContext<'_>) -> Result<Self, ViewSystemExecutionError> {
        let background = ViewProperty::from_archetype::<Background>(ctx);
        let kind: BackgroundKind =
            background.component_or_fallback(ctx, Background::descriptor_kind().component)?;

        Ok(match kind {
            BackgroundKind::GradientDark => Self {
                draw_data: Some(
                    renderer::GenericSkyboxDrawData::new(
                        ctx.render_ctx(),
                        renderer::GenericSkyboxType::GradientDark,
                    )?
                    .into(),
                ),
                clear_color: re_renderer::Rgba::TRANSPARENT, // All zero is slightly faster to clear usually.
                is_bright: false,
                outline_color: egui::Color32::WHITE,
            },

            BackgroundKind::GradientBright => Self {
                draw_data: Some(
                    renderer::GenericSkyboxDrawData::new(
                        ctx.render_ctx(),
                        renderer::GenericSkyboxType::GradientBright,
                    )?
                    .into(),
                ),
                clear_color: re_renderer::Rgba::TRANSPARENT, // All zero is slightly faster to clear usually.
                is_bright: true,
                outline_color: egui::Color32::BLACK,
            },

            BackgroundKind::SolidColor => {
                let color: Color = background
                    .component_or_fallback(ctx, Background::descriptor_color().component)?;
                // A translucent background shows the viewport background behind it.
                let behind = ctx.viewer_ctx.tokens().viewport_background;
                let visible_color = behind.blend(color.into());
                Self {
                    draw_data: None,
                    clear_color: color.into(),
                    is_bright: re_ui::is_bright(visible_color),
                    outline_color: re_ui::black_or_white_on(visible_color),
                }
            }
        })
    }
}
