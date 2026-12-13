use ply_rs_bw::ply::Header;
use ply_rs_bw::ply::{Property, PropertyAccess, PropertyAccessResult, PropertyType, ScalarType};

use re_sdk_types::{
    archetypes::Points2D,
    components::{Color, Position2D, Radius, Text},
};

#[derive(Default, Debug)]
pub(super) struct ParsedPoint2D {
    x: Option<f32>,
    y: Option<f32>,
    red: Option<u8>,
    green: Option<u8>,
    blue: Option<u8>,
    alpha: Option<u8>,
    radius: Option<f32>,
    label: Option<Text>,
}

impl ParsedPoint2D {
    const REQUIRED_PROPERTIES: &'static [(&'static str, PropertyType)] = &[
        ("x", PropertyType::Scalar(ScalarType::Float)),
        ("y", PropertyType::Scalar(ScalarType::Float)),
    ];
}

impl super::ParsedElement for ParsedPoint2D {
    type Output = Points2D;
    const PROPERTIES: &'static [&'static str] = &[
        "x", "y", "red", "green", "blue", "alpha", "radius", "label",
    ];

    fn matches(header: &Header) -> bool {
        header.elements.get("vertex").is_some_and(|element_def| {
            Self::REQUIRED_PROPERTIES.iter().all(|(name, prop)| {
                element_def
                    .properties
                    .get(*name)
                    .is_some_and(|p| p.data_type == *prop)
            })
        })
    }
}

impl FromIterator<ParsedPoint2D> for Points2D {
    fn from_iter<T: IntoIterator<Item = ParsedPoint2D>>(iter: T) -> Self {
        let (positions, colors, radii, labels) = iter
            .into_iter()
            .filter_map(|parsed| {
                let ParsedPoint2D {
                    x,
                    y,
                    red,
                    green,
                    blue,
                    alpha,
                    radius,
                    label,
                } = parsed;

                let color = match (red, green, blue) {
                    (Some(r), Some(g), Some(b)) => {
                        Some(Color::new((r, g, b, alpha.unwrap_or(255))))
                    }
                    _ => None,
                };

                Some((
                    Position2D::new(x?, y?),
                    color,
                    radius.map(Radius::from),
                    label,
                ))
            })
            .collect::<(Vec<_>, Vec<_>, Vec<_>, Vec<_>)>();

        let mut arch = Self::new(positions);
        if colors.iter().any(Option::is_some) {
            arch = arch.with_colors(
                colors
                    .into_iter()
                    .map(|opt| opt.unwrap_or_else(|| Color::from_rgb(255, 255, 255))),
            );
        }
        if radii.iter().any(Option::is_some) {
            arch = arch.with_radii(
                radii
                    .into_iter()
                    .map(|opt| opt.unwrap_or_else(|| Radius::from(1.0))),
            );
        }
        if labels.iter().any(Option::is_some) {
            arch = arch.with_labels(labels.into_iter().map(Option::unwrap_or_default));
        }
        arch
    }
}

impl PropertyAccess for ParsedPoint2D {
    fn new() -> Self {
        Self::default()
    }

    fn set_float(&mut self, property_name: &str, value: f32) -> PropertyAccessResult {
        match property_name {
            "x" => {
                self.x = Some(value);
            }
            "y" => {
                self.y = Some(value);
            }
            "radius" => {
                self.radius = Some(value);
            }
            _ => return PropertyAccessResult::Ignored,
        }
        PropertyAccessResult::Set
    }

    fn set_uchar(&mut self, property_name: &str, value: u8) -> PropertyAccessResult {
        match property_name {
            "red" => {
                self.red = Some(value);
            }
            "green" => {
                self.green = Some(value);
            }
            "blue" => {
                self.blue = Some(value);
            }
            "alpha" => {
                self.alpha = Some(value);
            }
            _ => return self.set_property(property_name, Property::UChar(value)),
        }
        PropertyAccessResult::Set
    }

    fn set_list_uchar(&mut self, property_name: &str, value: Vec<u8>) -> PropertyAccessResult {
        match property_name {
            "label" => {
                self.label = Some(String::from_utf8_lossy(&value).to_string().into());
            }
            _ => return self.set_property(property_name, Property::ListUChar(value)),
        }
        PropertyAccessResult::Set
    }

    fn set_property(&mut self, property_name: &str, _property: Property) -> PropertyAccessResult {
        // THis depends on fall through semantics of library. They start with speicalized types.
        match property_name {
            "x" | "y" => PropertyAccessResult::UnsupportedType,
            _ => PropertyAccessResult::Ignored,
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    fn into_parsed(contents: &[u8]) -> Points2D {
        let reader = std::io::BufReader::new(contents);
        let mut reader = ply_rs_bw::parser::Reader::new(reader);
        let header = ply_rs_bw::parser::Parser::<ply_rs_bw::ply::DefaultElement>::new()
            .read_header(&mut reader)
            .unwrap();
        super::super::parse_selected_element::<ParsedPoint2D>(&mut reader, &header, "vertex")
            .map(Points2D::from_iter)
            .unwrap()
    }

    #[test]
    fn ply_parses_optional_properties_and_ignores_extra_data() {
        // NOLINT_START ("uchar uchar" is valid PLY, not a double word)
        let contents = br#"ply
format ascii 1.0
element vertex 2
property float x
property float y
property uchar red
property uchar green
property uchar blue
property float radius
property list uchar uchar label
property float temperature
element edge 1
property int vertex1
property int vertex2
end_header
1 2 10 20 30 0.5 2 72 105 42
4 5 11 21 31 1.5 3 66 121 101 43
0 1
"#;
        // NOLINT_END
        let parsed = into_parsed(contents);

        let expected = Points2D::new([(1.0, 2.0), (4.0, 5.0)])
            .with_colors([0x0A141EFF, 0x0B151FFF])
            .with_radii([0.5, 1.5])
            .with_labels(["Hi", "Bye"]);

        similar_asserts::assert_eq!(parsed, expected);
    }

    #[test]
    fn ply_ignores_unsupported_optional_vertex_property_types() {
        let contents = br#"ply
format ascii 1.0
element vertex 1
property float x
property float y
property int label
end_header
1 2 42
"#;
        let parsed = into_parsed(contents);
        let expected = Points2D::new([(1.0, 2.0)]);

        similar_asserts::assert_eq!(parsed, expected);
    }

    #[test]
    fn ply_ignores_non_vertex_elements_even_when_they_reuse_known_property_names() {
        let contents = br#"ply
format ascii 1.0
element vertex 1
property float x
property float y
element edge 1
property int label
end_header
1 2
42
"#;
        let parsed = into_parsed(contents);
        let expected = Points2D::new([(1.0, 2.0)]);

        similar_asserts::assert_eq!(parsed, expected);
    }
}
