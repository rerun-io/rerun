use ply_rs_bw::ply::{Header, PropertyDef, PropertyType, ScalarType};

const FACE_INDEX_PROPERTIES: [&str; 3] = ["vertex_indices", "vertex_index", "vertex_index_list"];
const ELEMENT_FACE: &str = "face";

pub(super) fn is_mesh(header: &Header) -> bool {
    fn is_vertex_index_list(property_type: &PropertyDef) -> bool {
        matches!(
            property_type.data_type,
            PropertyType::List(
                _,
                ScalarType::Char
                    | ScalarType::UChar
                    | ScalarType::Short
                    | ScalarType::UShort
                    | ScalarType::Int
                    | ScalarType::UInt
            )
        )
    }

    header
        .elements
        .get(ELEMENT_FACE)
        .is_some_and(|element_def| {
            FACE_INDEX_PROPERTIES.iter().any(|&name| {
                element_def
                    .properties
                    .get(name)
                    .is_some_and(is_vertex_index_list)
            }) && element_def.count > 0
        })
        && header.elements.get("vertex").is_some()
}
