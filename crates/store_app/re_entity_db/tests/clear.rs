// https://github.com/rust-lang/rust-clippy/issues/10011
#![cfg(test)]

use std::sync::Arc;

use re_chunk::{Chunk, ComponentIdentifier, RowId};
use re_chunk_store::LatestAtQuery;
use re_entity_db::EntityDb;
use re_log_types::example_components::{MyColor, MyIndex, MyPoint, MyPoints};
use re_log_types::{EntityPath, StoreId, TimeInt, TimePoint, Timeline};
use re_types_core::ComponentBatch as _;
use re_types_core::archetypes::Clear;
use re_types_core::components::ClearIsRecursive;

// ---

fn query_latest_component<C: re_types_core::Component>(
    db: &EntityDb,
    entity_path: &EntityPath,
    query: &LatestAtQuery,
    component: ComponentIdentifier,
) -> Option<(TimeInt, RowId, C)> {
    re_tracing::profile_function!();

    let results = db.storage_engine().cache().latest_at(
        re_chunk_store::ChunkTrackingMode::Report,
        query,
        entity_path,
        [component],
    );

    let (data_time, row_id) = results.max_index();
    let data = results.component_mono::<C>(component)?;

    Some((data_time, row_id, data))
}

fn query_latest_component_clear(
    db: &EntityDb,
    entity_path: &EntityPath,
    query: &LatestAtQuery,
) -> Option<(TimeInt, RowId, ClearIsRecursive)> {
    re_tracing::profile_function!();

    let results = db.storage_engine().cache().latest_at(
        re_chunk_store::ChunkTrackingMode::Report,
        query,
        entity_path,
        [Clear::descriptor_is_recursive().component],
    );

    let (data_time, row_id) = results.max_index();
    let data =
        results.component_mono::<ClearIsRecursive>(Clear::descriptor_is_recursive().component)?;

    Some((data_time, row_id, data))
}

/// Complete test suite for the clear & pending clear paths.
#[test]
#[expect(deprecated)]
fn clears() -> anyhow::Result<()> {
    re_log::setup_logging();

    let mut db = EntityDb::new(StoreId::random(
        re_log_types::StoreKind::Recording,
        "test_app",
    ));

    let timeline_frame = Timeline::new_sequence("frame");

    let entity_path_parent: EntityPath = "parent".into();
    let entity_path_child1: EntityPath = "parent/child1".into();
    let entity_path_child2: EntityPath = "parent/deep/deep/down/child2".into();
    let entity_path_grandchild: EntityPath = "parent/child1/grandchild".into();

    // * Insert a 2D point & color for 'parent' at frame #10.
    // * Query 'parent' at frame #11 and make sure we find everything back.
    {
        let row_id = RowId::new();
        let timepoint = TimePoint::from_iter([(timeline_frame, 10)]);
        let point = MyPoint::new(1.0, 2.0);
        let color = MyColor::from(0xFF0000FF);
        let chunk = Chunk::builder(entity_path_parent.clone())
            .with_archetype(
                row_id,
                timepoint,
                &MyPoints::new([point]).with_colors([color]),
            )
            .build()?;

        db.add_chunk(&Arc::new(chunk))?;

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 11);
            let (_, _, got_point) = query_latest_component::<MyPoint>(
                &db,
                &entity_path_parent,
                &query,
                MyPoints::descriptor_points().component,
            )
            .unwrap();
            let (_, _, got_color) = query_latest_component::<MyColor>(
                &db,
                &entity_path_parent,
                &query,
                MyPoints::descriptor_colors().component,
            )
            .unwrap();

            similar_asserts::assert_eq!(point, got_point);
            similar_asserts::assert_eq!(color, got_color);
        }
    }

    // * Insert a 2D point for 'child1' at frame #10.
    // * Query 'child1' at frame #11 and make sure we find everything back.
    {
        let row_id = RowId::new();
        let timepoint = TimePoint::from_iter([(timeline_frame, 10)]);
        let point = MyPoint::new(42.0, 43.0);
        let chunk = Chunk::builder(entity_path_child1.clone())
            .with_archetype(row_id, timepoint, &MyPoints::new([point]))
            .build()?;

        db.add_chunk(&Arc::new(chunk))?;

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 11);
            let (_, _, got_point) = query_latest_component::<MyPoint>(
                &db,
                &entity_path_child1,
                &query,
                MyPoints::descriptor_points().component,
            )
            .unwrap();

            similar_asserts::assert_eq!(point, got_point);
        }
    }

    // * Insert a color for 'child2' at frame #10.
    // * Query 'child2' at frame #11 and make sure we find everything back.
    {
        let row_id = RowId::new();
        let timepoint = TimePoint::from_iter([(timeline_frame, 10)]);
        let color = MyColor::from(0x00AA00DD);
        let chunk = Chunk::builder(entity_path_child2.clone())
            .with_archetype(
                row_id,
                timepoint,
                &MyPoints::update_fields().with_colors([color]),
            )
            .build()?;

        db.add_chunk(&Arc::new(chunk))?;

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 11);
            let (_, _, got_color) = query_latest_component::<MyColor>(
                &db,
                &entity_path_child2,
                &query,
                MyPoints::descriptor_colors().component,
            )
            .unwrap();

            similar_asserts::assert_eq!(color, got_color);
        }
    }

    // * Clear (flat) 'parent' at frame #10.
    // * Query 'parent' at frame #11 and make sure we find nothing.
    // * Query 'child1' at frame #11 and make sure we find everything back.
    // * Query 'child2' at frame #11 and make sure we find everything back.
    {
        let row_id = RowId::new();
        let timepoint = TimePoint::from_iter([(timeline_frame, 10)]);
        let clear = Clear::flat();
        let chunk = Chunk::builder(entity_path_parent.clone())
            .with_archetype(row_id, timepoint, &clear)
            .build()?;

        db.add_chunk(&Arc::new(chunk))?;

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 11);

            // parent
            assert!(
                query_latest_component::<MyPoint>(
                    &db,
                    &entity_path_parent,
                    &query,
                    MyPoints::descriptor_points().component
                )
                .is_none()
            );
            assert!(
                query_latest_component::<MyColor>(
                    &db,
                    &entity_path_parent,
                    &query,
                    MyPoints::descriptor_colors().component
                )
                .is_none()
            );
            // the `Clear` component itself doesn't get cleared!
            let (_, _, got_clear) =
                query_latest_component_clear(&db, &entity_path_parent, &query).unwrap();
            similar_asserts::assert_eq!(
                clear.is_recursive.map(|batch| batch.array),
                got_clear
                    .serialized(Clear::descriptor_is_recursive())
                    .map(|batch| batch.array)
            );

            // child1
            assert!(
                query_latest_component::<MyPoint>(
                    &db,
                    &entity_path_child1,
                    &query,
                    MyPoints::descriptor_points().component
                )
                .is_some()
            );

            // child2
            assert!(
                query_latest_component::<MyColor>(
                    &db,
                    &entity_path_child2,
                    &query,
                    MyPoints::descriptor_colors().component
                )
                .is_some()
            );
        }
    }

    // * Clear (recursive) 'parent' at frame #10.
    // * Query 'parent' at frame #11 and make sure we find nothing.
    // * Query 'child1' at frame #11 and make sure we find nothing.
    // * Query 'child2' at frame #11 and make sure we find nothing.
    {
        let row_id = RowId::new();
        let timepoint = TimePoint::from_iter([(timeline_frame, 10)]);
        let clear = Clear::recursive();
        let chunk = Chunk::builder(entity_path_parent.clone())
            .with_archetype(row_id, timepoint, &clear)
            .build()?;

        db.add_chunk(&Arc::new(chunk))?;

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 11);

            // parent
            assert!(
                query_latest_component::<MyPoint>(
                    &db,
                    &entity_path_parent,
                    &query,
                    MyPoints::descriptor_points().component
                )
                .is_none()
            );
            assert!(
                query_latest_component::<MyColor>(
                    &db,
                    &entity_path_parent,
                    &query,
                    MyPoints::descriptor_colors().component
                )
                .is_none()
            );
            // the `Clear` component itself doesn't get cleared!
            let (_, _, got_clear) =
                query_latest_component_clear(&db, &entity_path_parent, &query).unwrap();
            similar_asserts::assert_eq!(
                clear.is_recursive.map(|batch| batch.array),
                got_clear
                    .serialized(Clear::descriptor_is_recursive())
                    .map(|batch| batch.array)
            );

            // child1
            assert!(
                query_latest_component::<MyPoint>(
                    &db,
                    &entity_path_child1,
                    &query,
                    MyPoints::descriptor_points().component
                )
                .is_none()
            );

            // child2
            assert!(
                query_latest_component::<MyColor>(
                    &db,
                    &entity_path_child2,
                    &query,
                    MyPoints::descriptor_colors().component
                )
                .is_none()
            );
        }
    }

    // * Insert an instance key for 'parent' at frame #9.
    // * Query 'parent' at frame #9 and make sure we find it back.
    // * Query 'parent' at frame #11 and make sure we do _not_ find it.
    {
        let row_id = RowId::new();
        let timepoint = TimePoint::from_iter([(timeline_frame, 9)]);
        let instance = MyIndex(0);
        let chunk = Chunk::builder(entity_path_parent.clone())
            .with_component_batches(
                row_id,
                timepoint,
                [(
                    re_log_types::example_components::MyIndex::partial_descriptor(),
                    &[instance] as _,
                )],
            )
            .build()?;

        db.add_chunk(&Arc::new(chunk))?;

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 9);
            let (_, _, got_instance) = query_latest_component::<MyIndex>(
                &db,
                &entity_path_parent,
                &query,
                MyIndex::partial_descriptor().component,
            )
            .unwrap();
            similar_asserts::assert_eq!(instance, got_instance);
        }

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 11);
            assert!(
                query_latest_component::<MyIndex>(
                    &db,
                    &entity_path_parent,
                    &query,
                    MyIndex::partial_descriptor().component,
                )
                .is_none()
            );
        }
    }

    // * Insert a 2D point for 'child1' at frame #9.
    // * Insert a color for 'child1' at frame #9.
    // * Query 'child1' at frame #9 and make sure we find everything back.
    // * Query 'child1' at frame #11 and make sure we do _not_ find anything.
    {
        let row_id = RowId::new();
        let timepoint = TimePoint::from_iter([(timeline_frame, 9)]);
        let point = MyPoint::new(42.0, 43.0);
        let color = MyColor::from(0xBBBBBBBB);
        let chunk = Chunk::builder(entity_path_child1.clone())
            .with_archetype(
                row_id,
                timepoint,
                &MyPoints::new([point]).with_colors([color]),
            )
            .build()?;

        db.add_chunk(&Arc::new(chunk))?;

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 9);
            let (_, _, got_point) = query_latest_component::<MyPoint>(
                &db,
                &entity_path_child1,
                &query,
                MyPoints::descriptor_points().component,
            )
            .unwrap();
            let (_, _, got_color) = query_latest_component::<MyColor>(
                &db,
                &entity_path_child1,
                &query,
                MyPoints::descriptor_colors().component,
            )
            .unwrap();

            similar_asserts::assert_eq!(point, got_point);
            similar_asserts::assert_eq!(color, got_color);
        }

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 11);
            assert!(
                query_latest_component::<MyPoint>(
                    &db,
                    &entity_path_child1,
                    &query,
                    MyPoints::descriptor_points().component
                )
                .is_none()
            );
            assert!(
                query_latest_component::<MyColor>(
                    &db,
                    &entity_path_child1,
                    &query,
                    MyPoints::descriptor_colors().component
                )
                .is_none()
            );
        }
    }

    // * Insert a color for 'child2' at frame #9.
    // * Insert a 2D point for 'child2' at frame #9.
    // * Query 'child2' at frame #9 and make sure we find everything back.
    // * Query 'child2' at frame #11 and make sure we do _not_ find anything.
    {
        let row_id = RowId::new();
        let timepoint = TimePoint::from_iter([(timeline_frame, 9)]);
        let color = MyColor::from(0x00AA00DD);
        let point = MyPoint::new(66.0, 666.0);
        let chunk = Chunk::builder(entity_path_child2.clone())
            .with_archetype(
                row_id,
                timepoint,
                &MyPoints::new([point]).with_colors([color]),
            )
            .build()?;

        db.add_chunk(&Arc::new(chunk))?;

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 9);
            let (_, _, got_point) = query_latest_component::<MyPoint>(
                &db,
                &entity_path_child2,
                &query,
                MyPoints::descriptor_points().component,
            )
            .unwrap();
            let (_, _, got_color) = query_latest_component::<MyColor>(
                &db,
                &entity_path_child2,
                &query,
                MyPoints::descriptor_colors().component,
            )
            .unwrap();

            similar_asserts::assert_eq!(color, got_color);
            similar_asserts::assert_eq!(point, got_point);
        }

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 11);
            assert!(
                query_latest_component::<MyPoint>(
                    &db,
                    &entity_path_child2,
                    &query,
                    MyPoints::descriptor_points().component
                )
                .is_none()
            );
            assert!(
                query_latest_component::<MyColor>(
                    &db,
                    &entity_path_child2,
                    &query,
                    MyPoints::descriptor_colors().component
                )
                .is_none()
            );
        }
    }

    // * Insert a color for 'grandchild' (new!) at frame #9.
    // * Query 'grandchild' at frame #9 and make sure we find everything back.
    // * Query 'grandchild' at frame #11 and make sure we do _not_ find anything.
    {
        let row_id = RowId::new();
        let timepoint = TimePoint::from_iter([(timeline_frame, 9)]);
        let color = MyColor::from(0x00AA00DD);
        let chunk = Chunk::builder(entity_path_grandchild.clone())
            .with_archetype(
                row_id,
                timepoint,
                &MyPoints::update_fields().with_colors([color]),
            )
            .build()?;

        db.add_chunk(&Arc::new(chunk))?;

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 9);
            let (_, _, got_color) = query_latest_component::<MyColor>(
                &db,
                &entity_path_grandchild,
                &query,
                MyPoints::descriptor_colors().component,
            )
            .unwrap();

            similar_asserts::assert_eq!(color, got_color);
        }

        {
            let query = LatestAtQuery::new(*timeline_frame.name(), 11);
            assert!(
                query_latest_component::<MyColor>(
                    &db,
                    &entity_path_grandchild,
                    &query,
                    MyPoints::descriptor_colors().component
                )
                .is_none()
            );
        }
    }

    Ok(())
}

#[test]
#[expect(deprecated)]
fn clears_respect_index_order() -> anyhow::Result<()> {
    re_log::setup_logging();

    let mut db = EntityDb::new(StoreId::random(
        re_log_types::StoreKind::Recording,
        "test_app",
    ));

    let timeline_frame = Timeline::new_sequence("frame");

    let entity_path: EntityPath = "parent".into();

    let row_id1 = RowId::new();
    let row_id2 = row_id1.next();
    let row_id3 = row_id2.next();

    let timepoint = TimePoint::from_iter([(timeline_frame, 10)]);

    let point = MyPoint::new(1.0, 2.0);
    let chunk = Chunk::builder(entity_path.clone())
        .with_archetype(row_id2, timepoint.clone(), &MyPoints::new([point]))
        .build()?;

    db.add_chunk(&Arc::new(chunk))?;

    {
        let query = LatestAtQuery::new(*timeline_frame.name(), 11);
        let (_, _, got_point) = query_latest_component::<MyPoint>(
            &db,
            &entity_path,
            &query,
            MyPoints::descriptor_points().component,
        )
        .unwrap();
        similar_asserts::assert_eq!(point, got_point);
    }

    let clear = Clear::recursive();
    let chunk = Chunk::builder(entity_path.clone())
        .with_archetype(
            row_id1, // older row id!
            timepoint.clone(),
            &clear,
        )
        .build()?;

    db.add_chunk(&Arc::new(chunk))?;

    {
        let query = LatestAtQuery::new(*timeline_frame.name(), 11);

        let (_, _, got_point) = query_latest_component::<MyPoint>(
            &db,
            &entity_path,
            &query,
            MyPoints::descriptor_points().component,
        )
        .unwrap();
        similar_asserts::assert_eq!(point, got_point);

        // the `Clear` component itself doesn't get cleared!
        let (_, _, got_clear) = query_latest_component_clear(&db, &entity_path, &query).unwrap();
        similar_asserts::assert_eq!(
            clear.is_recursive.map(|batch| batch.array),
            got_clear
                .serialized(Clear::descriptor_is_recursive())
                .map(|batch| batch.array)
        );
    }

    let clear = Clear::recursive();
    let chunk = Chunk::builder(entity_path.clone())
        .with_archetype(
            row_id3, // newer row id!
            timepoint.clone(),
            &clear,
        )
        .build()?;

    db.add_chunk(&Arc::new(chunk))?;

    {
        let query = LatestAtQuery::new(*timeline_frame.name(), 11);

        assert!(
            query_latest_component::<MyPoint>(
                &db,
                &entity_path,
                &query,
                MyPoints::descriptor_points().component
            )
            .is_none()
        );

        // the `Clear` component itself doesn't get cleared!
        let (_, _, got_clear) = query_latest_component_clear(&db, &entity_path, &query).unwrap();
        similar_asserts::assert_eq!(
            clear.is_recursive.map(|batch| batch.array),
            got_clear
                .serialized(Clear::descriptor_is_recursive())
                .map(|batch| batch.array)
        );
    }

    Ok(())
}

// ---

const FRAME: &str = "frame";

fn new_recording() -> EntityDb {
    EntityDb::new(StoreId::random(
        re_log_types::StoreKind::Recording,
        "test_app",
    ))
}

fn frame(frame: i64) -> TimePoint {
    TimePoint::from_iter([(Timeline::new_sequence(FRAME), frame)])
}

fn log(
    db: &mut EntityDb,
    entity_path: &EntityPath,
    timepoint: TimePoint,
    archetype: &dyn re_types_core::AsComponents,
) -> anyhow::Result<()> {
    let chunk = Chunk::builder(entity_path.clone())
        .with_archetype(RowId::new(), timepoint, archetype)
        .build()?;
    db.add_chunk(&Arc::new(chunk))?;
    Ok(())
}

fn latest_point(db: &EntityDb, entity_path: &EntityPath, frame: i64) -> Option<MyPoint> {
    query_latest_component::<MyPoint>(
        db,
        entity_path,
        &LatestAtQuery::new(FRAME.into(), frame),
        MyPoints::descriptor_points().component,
    )
    .map(|(_, _, point)| point)
}

/// A static recursive clear hides everything below it that is temporal, whenever it was logged,
/// and the static data that was logged before the clear.
#[test]
#[expect(deprecated)]
fn static_recursive_clear_hides_the_whole_subtree() -> anyhow::Result<()> {
    re_log::setup_logging();

    let mut db = new_recording();

    let parent: EntityPath = "parent".into();
    let temporal_child: EntityPath = "parent/temporal".into();
    let static_child: EntityPath = "parent/static".into();
    let late_child: EntityPath = "parent/late".into();
    let late_static_child: EntityPath = "parent/late_static".into();
    let sibling: EntityPath = "sibling".into();

    let point = MyPoint::new(1.0, 2.0);

    log(&mut db, &temporal_child, frame(10), &MyPoints::new([point]))?;
    log(
        &mut db,
        &static_child,
        TimePoint::STATIC,
        &MyPoints::new([point]),
    )?;
    log(&mut db, &sibling, frame(10), &MyPoints::new([point]))?;

    log(&mut db, &parent, TimePoint::STATIC, &Clear::recursive())?;

    log(&mut db, &late_child, frame(20), &MyPoints::new([point]))?;
    log(
        &mut db,
        &late_static_child,
        TimePoint::STATIC,
        &MyPoints::new([point]),
    )?;

    assert_eq!(latest_point(&db, &temporal_child, 30), None);
    assert_eq!(latest_point(&db, &static_child, 30), None);
    assert_eq!(latest_point(&db, &late_child, 30), None);
    assert_eq!(latest_point(&db, &late_static_child, 30), Some(point));
    assert_eq!(latest_point(&db, &sibling, 30), Some(point));

    Ok(())
}

/// A static flat clear hides the temporal data of its own entity, whenever it was logged, and
/// leaves the children alone.
#[test]
fn static_flat_clear_hides_all_temporal_data_of_its_entity() -> anyhow::Result<()> {
    re_log::setup_logging();

    let mut db = new_recording();

    let parent: EntityPath = "parent".into();
    let child: EntityPath = "parent/child".into();

    let point = MyPoint::new(1.0, 2.0);

    log(&mut db, &parent, frame(10), &MyPoints::new([point]))?;
    log(&mut db, &child, frame(10), &MyPoints::new([point]))?;

    log(&mut db, &parent, TimePoint::STATIC, &Clear::flat())?;

    log(&mut db, &parent, frame(20), &MyPoints::new([point]))?;

    assert_eq!(latest_point(&db, &parent, 15), None);
    assert_eq!(latest_point(&db, &parent, 30), None);
    assert_eq!(latest_point(&db, &child, 30), Some(point));

    Ok(())
}

/// A temporal recursive clear on a parent leaves the static data of its children visible.
#[test]
#[expect(deprecated)]
fn temporal_recursive_clear_keeps_static_data_of_a_child() -> anyhow::Result<()> {
    re_log::setup_logging();

    let mut db = new_recording();

    let parent: EntityPath = "parent".into();
    let child: EntityPath = "parent/child".into();

    let point = MyPoint::new(1.0, 2.0);

    log(&mut db, &child, TimePoint::STATIC, &MyPoints::new([point]))?;
    log(&mut db, &parent, frame(10), &Clear::recursive())?;

    assert_eq!(latest_point(&db, &child, 5), Some(point));
    assert_eq!(latest_point(&db, &child, 11), Some(point));

    Ok(())
}

/// A flat clear on a parent cancels an older recursive clear on that same parent, so the data of
/// a child comes back.
///
/// TODO(RR-895): this is wrong. The recursive clear should still apply to the child.
#[test]
#[expect(deprecated)]
fn flat_clear_cancels_an_older_recursive_clear_on_the_same_entity() -> anyhow::Result<()> {
    re_log::setup_logging();

    let mut db = new_recording();

    let parent: EntityPath = "parent".into();
    let child: EntityPath = "parent/child".into();

    let point = MyPoint::new(1.0, 2.0);

    log(&mut db, &child, frame(1), &MyPoints::new([point]))?;
    log(&mut db, &parent, frame(2), &Clear::recursive())?;
    log(&mut db, &parent, frame(4), &Clear::flat())?;

    assert_eq!(latest_point(&db, &child, 1), Some(point));
    assert_eq!(latest_point(&db, &child, 3), None);
    assert_eq!(latest_point(&db, &child, 5), Some(point));

    Ok(())
}
