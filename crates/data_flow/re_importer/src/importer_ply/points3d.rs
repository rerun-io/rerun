use ply_rs_bw::ply::{PropertyAccess, PropertyAccessResult};

use ply_rs_bw::ply::{Property, PropertyType, ScalarType};

use re_sdk_types::{
    archetypes::Points3D,
    components::{Color, Position3D, Radius, Text},
};

#[derive(Default, Debug)]
pub(super) struct ParsedPoint3D {
    x: Option<f32>,
    y: Option<f32>,
    z: Option<f32>,
    red: Option<u8>,
    green: Option<u8>,
    blue: Option<u8>,
    alpha: Option<u8>,
    radius: Option<f32>,
    label: Option<Text>,
}

impl ParsedPoint3D {
    const REQUIRED_PROPERTIES: &'static [(&'static str, PropertyType)] = &[
        ("x", PropertyType::Scalar(ScalarType::Float)),
        ("y", PropertyType::Scalar(ScalarType::Float)),
        ("z", PropertyType::Scalar(ScalarType::Float)),
    ];
}

impl super::ParsedElement for ParsedPoint3D {
    type Output = Points3D;
    const PROPERTIES: &'static [&'static str] = &[
        "x", "y", "z", "red", "green", "blue", "alpha", "radius", "label",
    ];

    fn matches(header: &ply_rs_bw::ply::Header) -> bool {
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

impl FromIterator<ParsedPoint3D> for Points3D {
    fn from_iter<T: IntoIterator<Item = ParsedPoint3D>>(iter: T) -> Self {
        let (positions, colors, radii, labels) = iter
            .into_iter()
            .filter_map(|parsed| {
                let ParsedPoint3D {
                    x,
                    y,
                    z,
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
                    Position3D::new(x?, y?, z.unwrap_or(0.0)), // potential 2D embedding,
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

impl PropertyAccess for ParsedPoint3D {
    fn new() -> Self {
        Self::default()
    }

    fn set_float(&mut self, property_name: &str, value: f32) -> PropertyAccessResult {
        match property_name {
            "x" => self.x = Some(value),
            "y" => self.y = Some(value),
            "z" => self.z = Some(value),
            "radius" => self.radius = Some(value),
            _ => return PropertyAccessResult::Ignored,
        }
        PropertyAccessResult::Set
    }

    fn set_uchar(&mut self, property_name: &str, value: u8) -> PropertyAccessResult {
        match property_name {
            "red" => self.red = Some(value),
            "green" => self.green = Some(value),
            "blue" => self.blue = Some(value),
            "alpha" => self.alpha = Some(value),
            _ => return self.set_property(property_name, Property::UChar(value)),
        }
        PropertyAccessResult::Set
    }

    fn set_list_uchar(&mut self, property_name: &str, values: Vec<u8>) -> PropertyAccessResult {
        match property_name {
            "label" => {
                self.label = Some(String::from_utf8_lossy(&values).to_string().into());
            }
            _ => return self.set_property(property_name, Property::ListUChar(values)),
        }
        PropertyAccessResult::Set
    }

    fn set_property(&mut self, property_name: &str, _property: Property) -> PropertyAccessResult {
        // THis depends on fall through semantics of library. They start with specialized types.
        match property_name {
            "x" | "y" | "z" => PropertyAccessResult::UnsupportedType,
            _ => PropertyAccessResult::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn into_parsed(contents: &[u8]) -> std::io::Result<Points3D> {
        let reader = std::io::BufReader::new(contents);
        let mut reader = ply_rs_bw::parser::Reader::new(reader);
        let header = ply_rs_bw::parser::Parser::<ply_rs_bw::ply::DefaultElement>::new()
            .read_header(&mut reader)
            .unwrap();
        super::super::parse_selected_element::<ParsedPoint3D>(&mut reader, &header, "vertex")
            .map(Points3D::from_iter)
    }

    #[test]
    fn ply_parses_optional_properties_and_ignores_extra_data() {
        // NOLINT_START ("uchar uchar" is valid PLY, not a double word)
        let contents = br#"ply
format ascii 1.0
element vertex 2
property float x
property float y
property float z
property uchar red
property uchar green
property uchar blue
property float radius
property list uchar uchar label
property float temperature
element face 1
property list uchar int vertex_index
end_header
1 2 3 10 20 30 0.5 2 72 105 42
4 5 6 11 21 31 1.5 3 66 121 101 43
3 0 1 1
"#;
        // NOLINT_END

        let parsed = into_parsed(contents).unwrap();
        let expected = Points3D::new([(1.0, 2.0, 3.0), (4.0, 5.0, 6.0)])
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
property float z
property int label
end_header
1 2 3 42
"#;

        let parsed = into_parsed(contents).unwrap();
        let expected = Points3D::new([(1.0, 2.0, 3.0)]);

        similar_asserts::assert_eq!(parsed, expected);
    }

    #[test]
    fn ply_ignores_non_vertex_elements_even_when_they_reuse_known_property_names() {
        let contents = br#"ply
format ascii 1.0
element vertex 1
property float x
property float y
property float z
element face 1
property int label
end_header
1 2 3
42
"#;

        let parsed = into_parsed(contents).unwrap();
        let expected = Points3D::new([(1.0, 2.0, 3.0)]);

        similar_asserts::assert_eq!(parsed, expected);
    }

    #[test]
    fn ply_without_z_loads_as_a_flat_cloud() {
        let contents = br#"ply
format ascii 1.0
element vertex 2
property float x
property float y
property uchar red
property uchar green
property uchar blue
end_header
1 2 10 20 30
4 5 40 50 60
"#;

        let parsed = into_parsed(contents).unwrap();
        let expected =
            Points3D::new([(1.0, 2.0, 0.0), (4.0, 5.0, 0.0)]).with_colors([0x0A141EFF, 0x28323CFF]);

        similar_asserts::assert_eq!(parsed, expected);
    }

    /// `x` and `y` are the two we cannot make up.
    #[test]
    fn ply_skips_vertices_missing_required_positions() {
        let contents = br#"ply
format ascii 1.0
element vertex 2
property float x
property float z
end_header
1 3
4 6
"#;

        let parsed = into_parsed(contents).unwrap();
        let expected = Points3D::new([] as [(f32, f32, f32); 0]);

        similar_asserts::assert_eq!(parsed, expected);
    }

    #[test]
    fn ply_reports_absolute_payload_line_numbers() {
        let contents = br#"ply
format ascii 1.0
element vertex 2
property float x
property float y
property float z
end_header
1 2 3
4 5
"#;
        let err = into_parsed(contents).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("Line 9:"));
    }

    #[test]
    fn ply_ignores_gaussian_splat_properties() {
        let contents = br#"ply
format ascii 1.0
element vertex 1
property float x
property float y
property float z
property float f_dc_0
property float f_dc_1
property float f_dc_2
property float opacity
property float scale_0
property float scale_1
property float scale_2
end_header
0 0 0 0 0 0 0 0 0 0
"#;

        // A reconstruction is `GaussianSplats3D`'s job; as a point cloud this is just a position.
        let parsed = into_parsed(contents).unwrap();
        let expected = Points3D::new([(0.0, 0.0, 0.0)]);

        similar_asserts::assert_eq!(parsed, expected);
    }

    #[test]
    fn ply_rejects_supported_vertex_properties_with_unsupported_types() {
        // NOLINT_START ("uchar uchar" is valid PLY, not a double word)
        let contents = br#"ply
format ascii 1.0
element vertex 1
property float x
property float y
property list uchar uchar z
end_header
1 2 1 255
"#;
        // NOLINT_END

        let err = into_parsed(contents).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("PLY property 'z'"));
    }

    /// The header is ASCII either way, so nothing above catches a wrongly decoded binary payload.
    #[test]
    fn ply_reads_binary_little_endian_payloads() {
        let mut contents = b"\
ply
format binary_little_endian 1.0
element vertex 2
property float x
property float y
property float z
end_header
"
        .to_vec();
        for value in [1.0f32, 2.0, 3.0, -4.0, 5.5, 6.0] {
            contents.extend_from_slice(&value.to_le_bytes());
        }

        let parsed = into_parsed(contents.as_slice()).unwrap();
        let expected = Points3D::new([(1.0, 2.0, 3.0), (-4.0, 5.5, 6.0)]);

        similar_asserts::assert_eq!(parsed, expected);
    }
}
