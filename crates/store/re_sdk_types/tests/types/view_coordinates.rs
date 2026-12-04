use std::sync::Arc;

use arrow::array::{FixedSizeListArray, UInt8Array};
use arrow::datatypes::{DataType, Field};
use re_sdk_types::archetypes::ViewCoordinates;
use re_sdk_types::encodings::{self, ViewDir};
use re_sdk_types::{
    Archetype as _, ArrowDataType as _, AsComponents as _, ComponentBatch as _, FromArrow as _,
    components,
};

#[test]
fn roundtrip() {
    let expected = ViewCoordinates {
        xyz: components::ViewCoordinates::new(ViewDir::Right, ViewDir::Down, ViewDir::Forward)
            .serialized(ViewCoordinates::descriptor_xyz()),
    };

    let arch = ViewCoordinates::RDF();

    similar_asserts::assert_eq!(expected, arch);

    eprintln!("arch = {arch:#?}");
    let serialized = arch.to_arrow().unwrap();
    for (field, array) in &serialized {
        // NOTE: Keep those around please, very useful when debugging.
        // eprintln!("field = {field:#?}");
        // eprintln!("array = {array:#?}");
        eprintln!("{} = {array:#?}", field.name());
    }

    let deserialized = ViewCoordinates::from_arrow(serialized).unwrap();
    similar_asserts::assert_eq!(expected, deserialized);
}

/// Previously, the underlying `ViewDir` datatype wasn't an enum, but used raw u8 values.
/// This test ensures that we're still compatible with this old version.
#[test]
fn legacy_arrow_layout_is_compatible() {
    let legacy_datatype =
        DataType::FixedSizeList(Arc::new(Field::new("item", DataType::UInt8, false)), 3);
    assert_eq!(
        encodings::ViewCoordinates::arrow_data_type(),
        legacy_datatype
    );

    let legacy_array = FixedSizeListArray::new(
        Arc::new(Field::new("item", DataType::UInt8, false)),
        3,
        Arc::new(UInt8Array::from(vec![3, 2, 5])),
        None,
    );
    let decoded = encodings::ViewCoordinates::from_arrow(&legacy_array).unwrap();

    assert_eq!(
        decoded,
        vec![encodings::ViewCoordinates([
            ViewDir::Right,
            ViewDir::Down,
            ViewDir::Forward,
        ])]
    );
}

/// Each of the four 2D orientations gets a right-handed Z,
/// and directions that don't fit 2D are rejected.
#[test]
fn for_2d() {
    use ViewDir::{Back, Down, Forward, Left, Right, Up};

    let for_2d = components::ViewCoordinates::for_2d;
    assert_eq!(for_2d(Right, Down), Ok(components::ViewCoordinates::RDF));
    assert_eq!(for_2d(Right, Up), Ok(components::ViewCoordinates::RUB));
    assert_eq!(for_2d(Left, Down), Ok(components::ViewCoordinates::LDB));
    assert_eq!(for_2d(Left, Up), Ok(components::ViewCoordinates::LUF));
    assert!(for_2d(Up, Down).is_err());
    assert!(for_2d(Right, Forward).is_err());
    assert!(for_2d(Back, Left).is_err());

    assert_eq!(
        ViewCoordinates::for_2d(Right, Up),
        Ok(ViewCoordinates::RUB())
    );
}

// ----------------------------------------------------------------------------

#[cfg(feature = "glam")]
#[test]
fn view_coordinates() {
    use glam::{Mat3, vec3};
    use re_sdk_types::view_coordinates::{Handedness, SignedAxis3};

    let rub_component =
        components::ViewCoordinates::new(ViewDir::Right, ViewDir::Up, ViewDir::Back);
    assert_eq!(rub_component.to_rub(), Mat3::IDENTITY);
    assert_eq!(rub_component.from_rub(), Mat3::IDENTITY);

    {
        assert!(
            "UUDDLRLRBAStart"
                .parse::<components::ViewCoordinates>()
                .is_err()
        );
        assert!("UUD".parse::<components::ViewCoordinates>().is_err());

        let rub = "RUB".parse::<components::ViewCoordinates>().unwrap();
        let bru = "BRU".parse::<components::ViewCoordinates>().unwrap();

        assert_eq!(rub, rub_component);

        assert_eq!(rub.to_rub(), Mat3::IDENTITY);
        assert_eq!(
            bru.to_rub(),
            Mat3::from_cols_array_2d(&[[0., 0., 1.], [1., 0., 0.], [0., 1., 0.]])
        );
        assert_eq!(bru.to_rub() * vec3(1.0, 0.0, 0.0), vec3(0.0, 0.0, 1.0));
    }

    {
        let cardinal_direction = [
            SignedAxis3::POSITIVE_X,
            SignedAxis3::NEGATIVE_X,
            SignedAxis3::POSITIVE_Y,
            SignedAxis3::NEGATIVE_Y,
            SignedAxis3::POSITIVE_Z,
            SignedAxis3::NEGATIVE_Z,
        ];

        for axis in cardinal_direction {
            for handedness in [Handedness::Right, Handedness::Left] {
                let system = components::ViewCoordinates::from_up_and_handedness(axis, handedness);
                assert_eq!(system.handedness(), Ok(handedness));

                let det = system.to_rub().determinant();
                assert!(det == -1.0 || det == 0.0 || det == 1.0);

                let short = system.describe_short();
                assert_eq!(short.parse(), Ok(system));
            }
        }
    }
}
