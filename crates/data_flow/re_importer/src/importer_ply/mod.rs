mod asset3d;
mod points2d;
mod points3d;
mod splats3d;

use crate::ImporterError;
use points2d::ParsedPoint2D;
use points3d::ParsedPoint3D;
use splats3d::Splat;

use std::io;

use itertools::Itertools as _;
use ply_rs_bw::parser::{Parser, Reader};
use ply_rs_bw::ply::PropertyAccess;
use ply_rs_bw::ply::{DefaultElement, Header};

use re_chunk::{Chunk, RowId};
use re_log_types::{EntityPath, TimePoint};
use re_sdk_types::AsComponents;
use re_sdk_types::archetypes::Asset3D;
use re_sdk_types::components::MediaType;

// Could be extended to multiple elements.
// Assumed `vertex`.
trait ParsedElement: PropertyAccess + Sized {
    type Output: FromIterator<Self> + AsComponents + 'static;
    const PROPERTIES: &'static [&'static str];
    fn matches(header: &Header) -> bool;
}

fn parse<T: ParsedElement>(
    reader: &mut Reader<impl io::BufRead>,
    header: &Header,
) -> io::Result<Option<Box<dyn AsComponents>>> {
    T::matches(header)
        .then(|| {
            parse_selected_element::<T>(reader, header, "vertex")
                .map(T::Output::from_iter)
                .map(|x| Box::new(x) as Box<dyn AsComponents>)
        })
        .transpose()
}

pub(crate) fn load_ply(
    _path: &std::path::Path,
    timepoint: TimePoint,
    entity_path: EntityPath,
    contents: Vec<u8>,
) -> Result<Box<dyn Iterator<Item = Chunk>>, ImporterError> {
    re_tracing::profile_function!();

    let mut reader = Reader::new(std::io::BufReader::new(contents.as_slice()));
    let header = Parser::<DefaultElement>::new()
        .read_header(&mut reader)
        .map_err(std::io::Error::from)?;

    if asset3d::is_mesh(&header) {
        let res = Asset3D::from_file_contents(contents, Some(MediaType::ply()));
        return Chunk::builder(entity_path)
            .with_archetype(RowId::new(), timepoint, &res)
            .build()
            .map(std::iter::once)
            .map_err(ImporterError::from)
            .map(|chunks| Box::new(chunks) as Box<dyn Iterator<Item = Chunk>>);
    }

    // Dispatch Table. Most restrictive first.
    [
        parse::<Splat>,
        parse::<ParsedPoint3D>,
        parse::<ParsedPoint2D>,
    ]
    .into_iter()
    .find_map(|candidate| candidate(&mut reader, &header).transpose())
    .unwrap_or_else(|| {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "PLY vertex element must contain at least \"x\" and \"y\". Contains: {:?}",
                header
                    .elements
                    .get("vertex")
                    .map(|e| e.properties.keys().clone().collect_vec())
            ),
        ))
    })
    .map_err(ImporterError::from)
    .map(|components| {
        Chunk::builder(entity_path)
            .with_archetype(RowId::new(), timepoint, &*components)
            .build()
            .map_err(ImporterError::from)
            .map(std::iter::once)
    })?
    .map(|chunks| Box::new(chunks) as Box<dyn Iterator<Item = Chunk>>)
}

/// PLY-rs have implicit semantic that you need to parse all elements regardless off if you only are interested in one.
/// This function will parse all elements, but only return the ones that are in `name`.
///
/// # Panics
/// Panics if `name` is not present in the header.
fn parse_selected_element<T: ParsedElement>(
    reader: &mut Reader<impl std::io::BufRead>,
    header: &Header,
    name: &str,
) -> io::Result<Vec<T>> {
    re_tracing::profile_function!();

    #[expect(clippy::unused_peekable)]
    let mut elements = header.elements.values().peekable();

    for elem_def in elements.peeking_take_while(|elem_def| elem_def.name != name) {
        re_log::warn!("Ignoring {:?} in .ply file", elem_def.name);
        Parser::<DefaultElement>::default()
            .read_payload_for_element(reader, elem_def, header)
            .map_err(io::Error::from)?;
    }

    let elem_def = elements
        .next()
        .expect("Existance of `name` is enforced as precondition");

    let res = Parser::<T>::new()
        .read_payload_for_element(
            reader,
            elem_def,
            header,
        )
        .map_err(io::Error::from);

    elem_def
        .properties
        .keys()
        .filter(|name| !T::PROPERTIES.contains(&name.as_str()))
        .for_each(|unsupported| {
            re_log::warn_once!("Ignored property of .ply file: {unsupported:?}");
        });

    for elem_def in elements {
        re_log::warn!("Ignoring {:?} in .ply file", elem_def.name);
    }

    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result_archtypes(contents: &[u8]) -> Result<Vec<String>, ImporterError> {
        load_ply(
            &std::path::PathBuf::from("foo.ply"),
            TimePoint::STATIC,
            "foo".into(),
            contents.to_vec(),
        )
        .map(|mut chunks| {
            chunks
                .next()
                .unwrap()
                .component_descriptors()
                .filter_map(|e| e.archetype.map(|x| x.to_string()))
                .collect()
        })
    }

    #[test]
    fn classifies_xy_points() {
        let contents = br#"ply
format ascii 1.0
element vertex 1
property float x
property float y
end_header
1 2
"#;
        assert!(
            result_archtypes(contents)
                .unwrap()
                .contains(&"rerun.archetypes.Points2D".to_owned())
        );
    }

    #[test]
    fn classifies_xyz_points() {
        let contents = br#"ply
format ascii 1.0
element vertex 1
property float x
property float y
property float z
end_header
1 2 3
"#;
        assert!(
            result_archtypes(contents)
                .unwrap()
                .contains(&"rerun.archetypes.Points3D".to_owned())
        );
    }

    #[test]
    fn classifies_faces_with_vertex_indices_as_a_mesh() {
        let contents = br#"ply
format ascii 1.0
element vertex 3
property float x
property float y
property float z
element face 1
property list uchar int vertex_indices
end_header
0 0 0
1 0 0
0 1 0
3 0 1 2
"#;
        assert!(
            result_archtypes(contents)
                .unwrap()
                .contains(&"rerun.archetypes.Asset3D".to_owned())
        );
    }

    /// `vertex_index` is not what the spec says, but it is common enough that the renderer
    /// reads it, so classification has to agree.
    #[test]
    fn classifies_faces_with_the_vertex_index_alias_as_a_mesh() {
        let contents = br#"ply
format ascii 1.0
element vertex 3
property float x
property float y
property float z
element face 1
property list uchar int vertex_index
end_header
0 0 0
1 0 0
0 1 0
3 0 1 2
"#;
        assert!(
            result_archtypes(contents)
                .unwrap()
                .contains(&"rerun.archetypes.Asset3D".to_owned())
        );
    }

    /// There is no topology to build a mesh out of, so show the user their vertices rather
    /// than hand the viewer an `Asset3D` it can only fail on.
    #[test]
    fn faces_without_index_properties_fall_back_to_points() {
        let contents = br#"ply
format ascii 1.0
element vertex 1
property float x
property float y
element face 1
property int material_index
end_header
1 2
7
"#;
        assert!(
            result_archtypes(contents)
                .unwrap()
                .contains(&"rerun.archetypes.Points2D".to_owned())
        );
    }

    #[test]
    fn faces_without_a_vertex_element_are_rejected() {
        let contents = br#"ply
format ascii 1.0
element face 1
property list uchar int vertex_indices
end_header
3 0 1 2
"#;
        assert!(result_archtypes(contents).is_err());
    }

    #[test]
    fn classifies_gaussian_splats() {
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
property float rot_0
property float rot_1
property float rot_2
property float rot_3
end_header
0 0 0 1 1 1 1 0 0 0 1 0 0 0
"#;
        assert!(
            result_archtypes(contents)
                .unwrap()
                .contains(&"rerun.archetypes.GaussianSplats3D".to_owned())
        );
    }

    #[test]
    fn vertices_without_y_are_rejected() {
        let contents = br#"ply
format ascii 1.0
element vertex 2
property float x
property float z
end_header
1 2
4 5
"#;

        let err = result_archtypes(contents).unwrap_err().to_string();
        assert!(
            err.contains("PLY vertex element must contain at least \"x\" and \"y\""),
            "{err}"
        );
        // The properties the vertex element *does* have, to make the mismatch obvious.
        assert!(err.contains("\"x\", \"z\""), "{err}");
    }

    #[test]
    fn zero_face_element_keeps_point_classification() {
        let contents = br#"ply
format ascii 1.0
element vertex 1
property float x
property float y
element face 0
property list uchar int vertex_indices
end_header
1 2
"#;
        assert!(
            result_archtypes(contents)
                .unwrap()
                .contains(&"rerun.archetypes.Points2D".to_owned())
        );
    }
}
