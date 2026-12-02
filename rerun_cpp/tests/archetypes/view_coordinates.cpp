#include "archetype_test.hpp"

#include <rerun/archetypes/view_coordinates.hpp>
#include <rerun/components/view_coordinates.hpp>

using namespace rerun::archetypes;

#define TEST_TAG "[view_coordinates][archetypes]"

SCENARIO(
    "ViewCoordinates archetype can be serialized with the same result whether from builder, static "
    "const, or manually.",
    TEST_TAG
) {
    GIVEN("Constructed from builder and manually") {
        auto from_builder = ViewCoordinates(
            rerun::encodings::ViewDir::Right,
            rerun::encodings::ViewDir::Down,
            rerun::encodings::ViewDir::Forward
        );

        ViewCoordinates from_manual;
        from_manual.xyz = rerun::ComponentBatch::from_loggable<rerun::components::ViewCoordinates>(
                              {
                                  rerun::encodings::ViewDir::Right,
                                  rerun::encodings::ViewDir::Down,
                                  rerun::encodings::ViewDir::Forward,
                              },
                              ViewCoordinates::Descriptor_xyz
        )
                              .value_or_throw();

        test_compare_archetype_serialization(from_manual, from_builder);
    }

    GIVEN("Constructed from builder and static") {
        auto from_builder = ViewCoordinates(
            rerun::encodings::ViewDir::Right,
            rerun::encodings::ViewDir::Down,
            rerun::encodings::ViewDir::Forward
        );

        test_compare_archetype_serialization(ViewCoordinates::RDF, from_builder);
    }
}

SCENARIO(
    "ViewCoordinates::for_2d picks a right-handed Z for each of the four 2D orientations and "
    "rejects directions that don't fit 2D.",
    TEST_TAG
) {
    using rerun::encodings::ViewDir;
    using Component = rerun::components::ViewCoordinates;

    const auto check = [](ViewDir x, ViewDir y, const Component& expected) {
        const auto result = Component::for_2d(x, y);
        REQUIRE(result.is_ok());
        CHECK(result.value.coordinates.coordinates == expected.coordinates.coordinates);
    };
    check(ViewDir::Right, ViewDir::Down, Component::RDF);
    check(ViewDir::Right, ViewDir::Up, Component::RUB);
    check(ViewDir::Left, ViewDir::Down, Component::LDB);
    check(ViewDir::Left, ViewDir::Up, Component::LUF);

    CHECK(Component::for_2d(ViewDir::Up, ViewDir::Down).is_err());
    CHECK(Component::for_2d(ViewDir::Right, ViewDir::Forward).is_err());

    const auto archetype = ViewCoordinates::for_2d(ViewDir::Right, ViewDir::Up);
    REQUIRE(archetype.is_ok());
    test_compare_archetype_serialization(archetype.value, ViewCoordinates::RUB);
}
