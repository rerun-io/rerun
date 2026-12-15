use half::f16;
use ply_rs_bw::ply::{Property, PropertyAccess, PropertyAccessResult, PropertyType, ScalarType};

use smallvec::SmallVec;

use re_sdk_types::{
    archetypes::GaussianSplats3D,
    components::{Color, Position3D, RotationQuat, Scale3D, SphericalHarmonics3Rgb},
    encodings::Quaternion,
};

#[derive(Debug)]
pub(super) struct Splat {
    cord: [f32; 3],
    /// As logit.
    opacity: f32,
    degree: [f32; 3],
    /// Logarithmic scale.
    scale: [f32; 3],
    /// Unnormalized quaternion (wxyz) for rotation.
    rotation: [f32; 4], // Quaternion (wxyz)
    sh: SmallVec<[f32; 3 * 2 * Self::NUM_SH_COEFFICIENTS]>, // Channel-major. x2 to avoid allocation.
}

impl super::ParsedElement for Splat {
    type Output = GaussianSplats3D;

    const PROPERTIES: &'static [&'static str] = &[
        "x", "y", "z", "f_dc_0", "f_dc_1", "f_dc_2", "opacity",
        "scale_0", "scale_1", "scale_2", "rot_0", "rot_1", "rot_2", "rot_3",
    ];

    fn matches(header: &ply_rs_bw::ply::Header) -> bool {
        header.elements.get("vertex").is_some_and(|element_def| {
            let b = Self::REQUIRED_FIELDS.iter().all(|(name, prop)| {
                element_def
                    .properties
                    .get(*name)
                    .is_some_and(|p| p.data_type == *prop)
            });

            if !b {
                return false;
            }

            let res = element_def
                .properties
                .keys()
                .filter(|name| name.starts_with(Self::F_REST_PREFIX))
                .count()
                .is_multiple_of(3);
            if !res {
                re_log::warn_once!(
                    "Number of `f_rest_*` properties in .ply file is not a multiple of 3. Won't parse as splat"
                );
            }
            res
        })
    }
}

impl Splat {
    const F_REST_PREFIX: &str = "f_rest_";
    const NUM_SH_COEFFICIENTS: usize =
        re_sdk_types::encodings::SphericalHarmonics3Rgb::NUM_COEFFICIENTS;
    const REQUIRED_FIELDS: &'static [(&'static str, PropertyType)] = &[
        ("x", PropertyType::Scalar(ScalarType::Float)),
        ("y", PropertyType::Scalar(ScalarType::Float)),
        ("z", PropertyType::Scalar(ScalarType::Float)),
        ("f_dc_0", PropertyType::Scalar(ScalarType::Float)),
        ("f_dc_1", PropertyType::Scalar(ScalarType::Float)),
        ("f_dc_2", PropertyType::Scalar(ScalarType::Float)),
        ("opacity", PropertyType::Scalar(ScalarType::Float)),
        ("scale_0", PropertyType::Scalar(ScalarType::Float)),
        ("scale_1", PropertyType::Scalar(ScalarType::Float)),
        ("scale_2", PropertyType::Scalar(ScalarType::Float)),
        ("rot_0", PropertyType::Scalar(ScalarType::Float)),
        ("rot_1", PropertyType::Scalar(ScalarType::Float)),
        ("rot_2", PropertyType::Scalar(ScalarType::Float)),
        ("rot_3", PropertyType::Scalar(ScalarType::Float)),
    ];

    fn color(&self) -> Color {
        let constant_basis = 0.5 * (1.0 / std::f32::consts::PI).sqrt();

        fn quantize(x: f32) -> u8 {
            (x.clamp(0.0, 1.0) * 255.0).round() as u8
        }

        fn sigmoid(x: f32) -> f32 {
            1.0 / (1.0 + (-x).exp())
        }

        let [r, g, b] = self
            .degree
            .map(|degree| quantize(0.5 + constant_basis * degree));

        Color::new((r, g, b, quantize(sigmoid(self.opacity))))
    }

    // also wxyz -> xyzw
    fn normalized_quaternion(&self) -> RotationQuat {
        let norm = self.rotation.iter().map(|v| v * v).sum::<f32>().sqrt();
        let [w, x, y, z] = self.rotation;
        if norm < 1e-6 {
            RotationQuat(Quaternion::IDENTITY)
        } else {
            RotationQuat(Quaternion::from_xyzw([
                x / norm,
                y / norm,
                z / norm,
                w / norm,
            ]))
        }
    }

    // pivot
    fn sh_coefficient(&self) -> Option<SphericalHarmonics3Rgb> {
        if self.sh.is_empty() {
            return None;
        }

        let mut channels: [_; 3] = self
            .sh
            .chunks_exact(self.sh.len() / 3)
            .map(IntoIterator::into_iter)
            .take(3)
            .collect::<Vec<_>>()
            .try_into()
            .expect("3 channels precondition is enforced by Self::matches");

        let coefficients: [[f16; 3]; Self::NUM_SH_COEFFICIENTS] = std::array::from_fn(|_| {
            let r = channels[0].next().unwrap_or(&0.0);
            let g = channels[1].next().unwrap_or(&0.0);
            let b = channels[2].next().unwrap_or(&0.0);
            [f16::from_f32(*r), f16::from_f32(*g), f16::from_f32(*b)]
        });
        Some(re_sdk_types::encodings::SphericalHarmonics3Rgb(coefficients).into())
    }
}

impl FromIterator<Splat> for GaussianSplats3D {
    fn from_iter<T: IntoIterator<Item = Splat>>(iter: T) -> Self {
        let (centers, scales, quaternions, colors, sh_coefficients) = iter
            .into_iter()
            .map(|splat| {
                let sh1 = splat.sh_coefficient();
                let quat = splat.normalized_quaternion();
                let color = splat.color();
                let Splat {
                    cord: [x, y, z],
                    opacity: _,
                    degree: _,
                    scale,
                    rotation: _,
                    sh: _,
                } = splat;

                (
                    Position3D::new(x, y, z),
                    Scale3D::from([scale[0].exp(), scale[1].exp(), scale[2].exp()]),
                    quat,
                    color,
                    sh1,
                )
            })
            .collect::<(Vec<_>, Vec<_>, Vec<_>, Vec<_>, Vec<_>)>();

        let sh_coefficients = sh_coefficients.into_iter().collect::<Option<Vec<_>>>();

        let res = Self::new(centers)
            .with_scales(scales)
            .with_quaternions(quaternions)
            .with_colors(colors);

        if let Some(sh) = sh_coefficients {
            res.with_sh_coefficients(sh)
        } else {
            res
        }
    }
}

impl PropertyAccess for Splat {
    fn new() -> Self {
        Self::default()
    }

    fn set_property(&mut self, key: &str, property: Property) -> PropertyAccessResult {
        if Self::REQUIRED_FIELDS.contains(&(key, PropertyType::Scalar(ScalarType::Float))) {
            match (key, property.to_f32_lossy()) {
                (_, None) => return PropertyAccessResult::UnsupportedType,
                ("x", Some(x)) => self.cord[0] = x,
                ("y", Some(y)) => self.cord[1] = y,
                ("z", Some(z)) => self.cord[2] = z,
                ("f_dc_0", Some(f_dc_0)) => self.degree[0] = f_dc_0,
                ("f_dc_1", Some(f_dc_1)) => self.degree[1] = f_dc_1,
                ("f_dc_2", Some(f_dc_2)) => self.degree[2] = f_dc_2,
                ("opacity", Some(opacity)) => self.opacity = opacity,
                ("scale_0", Some(scale_0)) => self.scale[0] = scale_0,
                ("scale_1", Some(scale_1)) => self.scale[1] = scale_1,
                ("scale_2", Some(scale_2)) => self.scale[2] = scale_2,
                ("rot_0", Some(rot_0)) => self.rotation[0] = rot_0,
                ("rot_1", Some(rot_1)) => self.rotation[1] = rot_1,
                ("rot_2", Some(rot_2)) => self.rotation[2] = rot_2,
                ("rot_3", Some(rot_3)) => self.rotation[3] = rot_3,
                ("nx" | "ny" | "nz", _) => return PropertyAccessResult::Ignored,
                _ => unreachable!(),
            }
        } else {
            match (key, property.to_f32_lossy()) {
                (_, None) => return PropertyAccessResult::Ignored,
                (key, property) if key.starts_with(Self::F_REST_PREFIX) => {
                    self.sh.push(property.unwrap_or(0.0));
                }
                (_, _) => return PropertyAccessResult::Ignored,
            }
        }
        PropertyAccessResult::Set
    }
}

impl Default for Splat {
    fn default() -> Self {
        Self {
            cord: [0.0; 3],
            opacity: f32::INFINITY,
            degree: [0.0; 3],
            scale: [0.0; 3],
            rotation: [1.0, 0.0, 0.0, 0.0],
            sh: SmallVec::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ParsedElement as _;
    use super::*;
    use re_types_core::FromArrow as _;

    fn into_header(contents: &[u8]) -> std::io::Result<ply_rs_bw::ply::Header> {
        let reader = std::io::BufReader::new(contents);
        let mut reader = ply_rs_bw::parser::Reader::new(reader);
        ply_rs_bw::parser::Parser::<ply_rs_bw::ply::DefaultElement>::new()
            .read_header(&mut reader)
            .map_err(std::io::Error::from)
    }

    fn into_parsed(contents: &[u8]) -> std::io::Result<GaussianSplats3D> {
        let reader = std::io::BufReader::new(contents);
        let mut reader = ply_rs_bw::parser::Reader::new(reader);
        let header = ply_rs_bw::parser::Parser::<ply_rs_bw::ply::DefaultElement>::new()
            .read_header(&mut reader)
            .unwrap();
        super::super::parse_selected_element::<Splat>(&mut reader, &header, "vertex")
            .map(GaussianSplats3D::from_iter)
    }

    fn centers(g: &GaussianSplats3D) -> Vec<Position3D> {
        g.centers
            .as_ref()
            .map(|c| Position3D::from_arrow(&c.array).unwrap())
            .unwrap_or_default()
    }

    fn scales(g: &GaussianSplats3D) -> Vec<Scale3D> {
        g.scales
            .as_ref()
            .map(|c| Scale3D::from_arrow(&c.array).unwrap())
            .unwrap_or_default()
    }

    fn quaternions(g: &GaussianSplats3D) -> Vec<RotationQuat> {
        g.quaternions
            .as_ref()
            .map(|c| RotationQuat::from_arrow(&c.array).unwrap())
            .unwrap_or_default()
    }

    fn colors(g: &GaussianSplats3D) -> Vec<Color> {
        g.colors
            .as_ref()
            .map(|c| Color::from_arrow(&c.array).unwrap())
            .unwrap_or_default()
    }

    fn sh_coefficients(g: &GaussianSplats3D) -> Vec<SphericalHarmonics3Rgb> {
        g.sh_coefficients
            .as_ref()
            .map(|c| SphericalHarmonics3Rgb::from_arrow(&c.array).unwrap())
            .unwrap_or_default()
    }

    /// A header with the given number of `f_rest_*` properties.
    fn header(num_splats: usize, num_f_rest: usize) -> String {
        use std::fmt::Write as _;

        let mut header = format!(
            "ply\nformat ascii 1.0\nelement vertex {num_splats}\n\
             property float x\nproperty float y\nproperty float z\n\
             property float nx\nproperty float ny\nproperty float nz\n\
             property float f_dc_0\nproperty float f_dc_1\nproperty float f_dc_2\n"
        );
        for i in 0..num_f_rest {
            writeln!(header, "property float f_rest_{i}").ok();
        }
        header.push_str(
            "property float opacity\n\
             property float scale_0\nproperty float scale_1\nproperty float scale_2\n\
             property float rot_0\nproperty float rot_1\nproperty float rot_2\nproperty float rot_3\n\
             end_header\n",
        );
        header
    }

    /// A vertex line with `f_rest_i = i`; everything else is zero, but for an identity rotation.
    fn vertex_line(num_f_rest: usize) -> String {
        use std::fmt::Write as _;

        let mut line = String::from("0 0 0 0 0 0  0 0 0 ");
        for i in 0..num_f_rest {
            write!(line, " {i}").ok();
        }
        line.push_str("  0  0 0 0  1 0 0 0\n");
        line
    }

    #[test]
    fn detection() {
        let splat = header(0, 45);
        assert!(into_header(splat.as_bytes()).is_ok_and(|header| Splat::matches(&header)));

        let no_f_rest = header(0, 0);
        assert!(Splat::matches(&into_header(no_f_rest.as_bytes()).unwrap()));

        let plain_point_cloud = "\
ply
format ascii 1.0
element vertex 1
property float x
property float y
property float z
property uchar red
property uchar green
property uchar blue
end_header
0 0 0 10 20 30
";

        let header = into_header(plain_point_cloud.as_bytes());
        let header2 = into_header(b"not a ply file");
        assert!(!header.is_ok_and(|header| Splat::matches(&header)));
        assert!(!header2.is_ok_and(|header| Splat::matches(&header)));
    }

    #[test]
    fn conversions() {
        // No SH rest coefficients; exercises scale/opacity/quaternion/color conversions.
        let mut ply = header(2, 0);
        // x y z nx ny nz f_dc*3 opacity scale*3 rot*4 (wxyz)
        ply.push_str("1 2 3 0 0 0  0 0 0  0  0 0 0  2 0 0 0\n");
        ply.push_str("4 5 6 0 0 0  10 0 -10  -0.4054651  1 -1 0  0 3 0 4\n");

        let g = into_parsed(ply.as_bytes()).unwrap();
        assert_eq!(
            centers(&g),
            vec![
                Position3D::new(1.0, 2.0, 3.0),
                Position3D::new(4.0, 5.0, 6.0)
            ]
        );

        // scale = exp(raw):
        let s = scales(&g);
        assert_eq!(s[0], Scale3D::from([1.0, 1.0, 1.0]));
        let s1: [f32; 3] = [s[1].0.x(), s[1].0.y(), s[1].0.z()];
        let expected = [1.0f32.exp(), (-1.0f32).exp(), 1.0];
        for (a, b) in std::iter::zip(s1, expected) {
            assert!((a - b).abs() < 1e-6, "{a} vs {b}");
        }

        // quaternion: wxyz → xyzw, normalized. (2,0,0,0) → identity; (0,3,0,4) → (0.6, 0, 0.8, 0).
        assert_eq!(
            quaternions(&g),
            vec![
                RotationQuat(Quaternion::from_xyzw([0.0, 0.0, 0.0, 1.0])),
                RotationQuat(Quaternion::from_xyzw([0.6, 0.0, 0.8, 0.0])),
            ]
        );

        // color: rgb = 0.5 + C0 * f_dc (clamped), alpha = sigmoid(opacity).
        // First: dc=0 → 128, opacity=0 → sigmoid(0)=0.5 → 128.
        // Second: dc=±10 → clamped to 255/0, dc=0 → 128; sigmoid(-0.4054651) = 0.4 → 102.
        assert_eq!(
            colors(&g),
            vec![
                Color::new((128, 128, 128, 128)),
                Color::new((255, 128, 0, 102))
            ]
        );

        assert!(sh_coefficients(&g).is_empty());
    }

    #[test]
    fn sh_transposed_and_zero_padded() {
        // Degree 1: 3 coefficients per channel, stored channel-major in the PLY:
        // [R1 R2 R3  G1 G2 G3  B1 B2 B3]
        let mut ply = header(1, 9);
        ply.push_str("0 0 0 0 0 0  0 0 0  1 2 3 4 5 6 7 8 9  0  0 0 0  1 0 0 0\n");

        let g = into_parsed(ply.as_bytes()).unwrap();
        let sh = sh_coefficients(&g);
        assert_eq!(sh.len(), 1);

        // Coefficient-major: [[R1 G1 B1] [R2 G2 B2] [R3 G3 B3] [0 0 0] …]
        let mut expected = [[half::f16::ZERO; 3]; Splat::NUM_SH_COEFFICIENTS];
        for (i, v) in [1.0, 4.0, 7.0, 2.0, 5.0, 8.0, 3.0, 6.0, 9.0]
            .into_iter()
            .enumerate()
        {
            expected[i / 3][i % 3] = half::f16::from_f32(v);
        }
        assert_eq!(sh[0].0.0, expected);
    }

    #[test]
    fn full_degree_3() {
        let num_f_rest = 3 * Splat::NUM_SH_COEFFICIENTS;
        let mut ply = header(1, num_f_rest);
        ply.push_str(&vertex_line(num_f_rest));

        //let g = GaussianSplats3D::from_ply_file_contents(ply.as_bytes(), None).unwrap();
        let g = into_parsed(ply.as_bytes()).unwrap();
        let sh = sh_coefficients(&g);
        assert_eq!(sh.len(), 1);

        // channel-major input: R = 0..15, G = 15..30, B = 30..45.
        for (coefficient, rgb) in sh[0].0.0.iter().enumerate() {
            for (channel, value) in rgb.iter().enumerate() {
                assert_eq!(
                    *value,
                    half::f16::from_f32(
                        (channel * Splat::NUM_SH_COEFFICIENTS + coefficient) as f32
                    )
                );
            }
        }
    }

    /// A higher-degree file must be truncated to degree 3, not read at the wrong stride.
    #[test]
    fn higher_degree_is_truncated() {
        // Degree 4: 24 coefficients per channel, so R = 0..24, G = 24..48, B = 48..72.
        let num_sh_per_channel = 24;
        let num_f_rest = 3 * num_sh_per_channel;
        let mut ply = header(1, num_f_rest);
        ply.push_str(&vertex_line(num_f_rest));

        let g = into_parsed(ply.as_bytes()).unwrap();
        let sh = sh_coefficients(&g);
        assert_eq!(sh.len(), 1);

        for (coefficient, rgb) in sh[0].0.0.iter().enumerate() {
            for (channel, value) in rgb.iter().enumerate() {
                assert_eq!(
                    *value,
                    half::f16::from_f32((channel * num_sh_per_channel + coefficient) as f32),
                    "coefficient {coefficient}, channel {channel}"
                );
            }
        }
    }

    /// Not a multiple of three: the channel layout is unknowable.
    /// regardless of major, it would be multiple of 3.
    /// Disallow matching.
    #[test]
    fn ragged_f_rest_drops_sh() {
        let mut ply = header(1, 10);
        ply.push_str(&vertex_line(10));
        let _g = into_parsed(ply.as_bytes()).unwrap();

        assert!(!Splat::matches(&into_header(ply.as_bytes()).unwrap()));
    }

    #[test]
    fn rejects_plain_point_cloud() {
        let ply = "\
ply
format ascii 1.0
element vertex 1
property float x
property float y
property float z
end_header
0 0 0
";
        assert!(!Splat::matches(&into_header(ply.as_bytes()).unwrap()));
    }

    #[test]
    fn rejects_missing_vertex_element() {
        let ply = "\
ply
format ascii 1.0
element face 0
property list uchar int vertex_index
end_header
";;
        assert!(!Splat::matches(&into_header(ply.as_bytes()).unwrap()));
    }

    /// A header can claim any number of vertices; believing it must not blow up the process.
    #[test]
    fn absurd_vertex_count_errors_instead_of_aborting() {
        let ply = header(100_000_000_000, 0);
        let err = into_parsed(ply.as_bytes()).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn binary_little_endian() {
        let mut ply = header(1, 0)
            .replace("format ascii 1.0", "format binary_little_endian 1.0")
            .into_bytes();
        // x y z nx ny nz f_dc*3 opacity scale*3 rot*4
        let values: [f32; 17] = [
            1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
        ];
        for v in values {
            ply.extend_from_slice(&v.to_le_bytes());
        }
        let g = into_parsed(&ply).unwrap();
        assert_eq!(centers(&g), vec![Position3D::new(1.0, 2.0, 3.0)]);
    }
}
