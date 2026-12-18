use egui::Color32;

/// WCAG 2.1 contrast ratio between two opaque colors, in `[1, 21]`.
///
/// See <https://www.w3.org/TR/WCAG21/#dfn-contrast-ratio>.
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let luminance = |color: Color32| {
        let rgba = egui::Rgba::from(color);
        0.2126 * rgba.r() + 0.7152 * rgba.g() + 0.0722 * rgba.b()
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Whether black has more contrast on `color` than white does, ignoring alpha.
///
/// Compares the WCAG 2.1 contrast ratios.
pub fn is_bright(color: Color32) -> bool {
    let color = color.to_opaque();
    contrast_ratio(color, Color32::WHITE) < contrast_ratio(color, Color32::BLACK)
}

/// Black on a bright `background`, white on a dark one.
///
/// See [`is_bright`].
pub fn black_or_white_on(background: Color32) -> Color32 {
    if is_bright(background) {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_black_or_white_on() {
        assert_eq!(black_or_white_on(Color32::WHITE), Color32::BLACK);
        assert_eq!(black_or_white_on(Color32::BLACK), Color32::WHITE);
        assert_eq!(black_or_white_on(Color32::YELLOW), Color32::BLACK);
        assert_eq!(black_or_white_on(Color32::DARK_BLUE), Color32::WHITE);
    }
}
