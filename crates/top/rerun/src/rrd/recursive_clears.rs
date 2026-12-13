//! Rewrite the recursive [`Clear`]s of a recording as flat ones, one chunk at a time.
//!
//! [`Clear`]: re_types_core::archetypes::Clear

use std::collections::BTreeMap;
use std::sync::Arc;

use arrow::array::{Array as _, BooleanArray as ArrowBooleanArray, ListArray as ArrowListArray};
use arrow::buffer::BooleanBuffer as ArrowBooleanBuffer;
use re_arrow_util::ArrowArrayDowncastRef as _;
use re_chunk::external::nohash_hasher::{IntMap, IntSet};
use re_chunk::{Chunk, ChunkResult, EntityPath, RowId, TimelineName};
use re_types_core::{SerializedComponentColumn, archetypes};

/// What [`expand_recursive_clears_file`](crate::rrd::expand_recursive_clears_file) changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecursiveClearExpansion {
    /// Number of rows that held a recursive `Clear`, and now hold a flat one.
    pub num_recursive_rows: u64,

    /// Number of flat `Clear` rows that were added to descendants.
    pub num_added_rows: u64,

    /// Number of entities that got at least one added row.
    pub num_entities_with_added_rows: u64,

    /// Number of rewritten rows that latest-at queries stopped applying to the descendants at
    /// some point, on an entity that has descendants with data.
    ///
    /// Latest-at queries only look at the latest `Clear` of an ancestor, so a recursive `Clear`
    /// stops applying to the descendants once a `Clear` that is not recursive becomes the latest
    /// one on the same entity (<https://github.com/rerun-io/rerun/issues/7631>).
    /// That is a flat `Clear` at a later time of some timeline, or at the same time with a higher
    /// [`RowId`], or static.
    /// A flat `Clear` that latest-at queries never find does not count: one with a recursive
    /// `Clear` at the same time and a higher `RowId`, or one under a static recursive `Clear`.
    /// The rows added to the descendants always apply.
    pub num_recursive_rows_with_later_flat_clear: u64,
}

impl std::ops::AddAssign for RecursiveClearExpansion {
    fn add_assign(&mut self, rhs: Self) {
        let Self {
            num_recursive_rows,
            num_added_rows,
            num_entities_with_added_rows,
            num_recursive_rows_with_later_flat_clear,
        } = rhs;

        self.num_recursive_rows += num_recursive_rows;
        self.num_added_rows += num_added_rows;
        self.num_entities_with_added_rows += num_entities_with_added_rows;
        self.num_recursive_rows_with_later_flat_clear += num_recursive_rows_with_later_flat_clear;
    }
}

/// The `Clear` that latest-at queries find on one entity: the static one, and the one at each
/// time of each timeline.
///
/// Each is the `Clear` row with the highest [`RowId`], with whether it is recursive.
#[derive(Default)]
struct LatestClears {
    static_clear: Option<(RowId, bool)>,
    per_timeline: IntMap<TimelineName, BTreeMap<i64, (RowId, bool)>>,
}

impl LatestClears {
    fn add(&mut self, rows: &Chunk, is_recursive: bool) {
        if rows.is_static() {
            for row_id in rows.row_ids() {
                self.static_clear = self.static_clear.max(Some((row_id, is_recursive)));
            }
        } else {
            for (timeline, time_column) in rows.timelines() {
                let per_time = self.per_timeline.entry(*timeline).or_default();
                for (time, row_id) in
                    std::iter::zip(time_column.times_raw().iter().copied(), rows.row_ids())
                {
                    let latest = per_time.entry(time).or_insert((row_id, is_recursive));
                    *latest = (*latest).max((row_id, is_recursive));
                }
            }
        }
    }

    /// The latest flat `Clear` that latest-at queries find, once every `Clear` was added.
    fn into_latest_flat_clears(self) -> LatestFlatClears {
        let Self {
            static_clear,
            per_timeline,
        } = self;

        LatestFlatClears {
            static_clear,
            per_timeline: per_timeline
                .into_iter()
                .filter_map(|(timeline, per_time)| {
                    per_time
                        .into_iter()
                        .rev()
                        .find(|(_time, (_row_id, is_recursive))| !is_recursive)
                        .map(|(time, (row_id, _is_recursive))| (timeline, (time, row_id)))
                })
                .collect(),
        }
    }
}

/// The static `Clear` of one entity, and the latest time of each timeline at which latest-at
/// queries find a flat `Clear`, with its [`RowId`].
struct LatestFlatClears {
    static_clear: Option<(RowId, bool)>,
    per_timeline: IntMap<TimelineName, (i64, RowId)>,
}

impl LatestFlatClears {
    /// How many of the recursive `rows` have a flat `Clear` after them that latest-at queries
    /// find.
    fn num_rows_with_later_flat_clear(&self, rows: &Chunk) -> u64 {
        let num_rows = match self.static_clear {
            // Latest-at queries always find the static `Clear` when there is one.
            Some((latest, false)) if rows.is_static() => {
                rows.row_ids().filter(|row_id| *row_id < latest).count()
            }
            Some((_latest, false)) => rows.num_rows(),
            Some((_latest, true)) => 0,
            None if rows.is_static() => 0,
            None => {
                let mut has_later = vec![false; rows.num_rows()];
                for (timeline, time_column) in rows.timelines() {
                    let Some(latest_flat) = self.per_timeline.get(timeline) else {
                        continue;
                    };
                    for (has_later, time, row_id) in itertools::izip!(
                        &mut has_later,
                        time_column.times_raw().iter().copied(),
                        rows.row_ids()
                    ) {
                        *has_later |= (time, row_id) < *latest_flat;
                    }
                }
                has_later.into_iter().filter(|has_later| *has_later).count()
            }
        };

        num_rows as u64
    }
}

/// Rewrites the recursive [`Clear`]s of one recording as flat ones, one chunk at a time.
///
/// Each row that holds a recursive `Clear` becomes a flat `Clear`, and every descendant of its
/// entity that has data gets a flat `Clear` row with the same [`RowId`] and the same index values
/// (or no index values, if the row is static).
/// Descendants without data get nothing, and neither do the entities of a reserved namespace,
/// such as `/__properties`, unless the recursive `Clear` is in that namespace too.
///
/// Every chunk of the recording must go through [`Self::expand`], in any order, before
/// [`Self::finish`] can count [`RecursiveClearExpansion::num_recursive_rows_with_later_flat_clear`].
///
/// Memory grows with the number of entities and of `Clear` rows, not with the size of the data.
///
/// [`Clear`]: archetypes::Clear
pub struct RecursiveClearExpander {
    /// Sorted, so that the added chunks come out in a stable order.
    entities_with_data: Vec<EntityPath>,
    descendants_per_entity: IntMap<EntityPath, Vec<EntityPath>>,
    entities_with_added_rows: IntSet<EntityPath>,
    latest_clears: IntMap<EntityPath, LatestClears>,

    /// The recursive rows of entities with descendants, `Clear` column only, kept until
    /// [`Self::finish`] knows every `Clear`.
    recursive_rows_with_descendants: Vec<Chunk>,
    expansion: RecursiveClearExpansion,
}

impl RecursiveClearExpander {
    /// `entities_with_data` must hold every entity of the recording that has at least one
    /// chunk with rows, as listed by the recording's RRD manifest.
    /// An entity missing from it gets no added rows.
    pub fn new(entities_with_data: impl IntoIterator<Item = EntityPath>) -> Self {
        let mut entities_with_data: Vec<EntityPath> = entities_with_data.into_iter().collect();
        entities_with_data.sort();
        entities_with_data.dedup();

        Self {
            entities_with_data,
            descendants_per_entity: IntMap::default(),
            entities_with_added_rows: IntSet::default(),
            latest_clears: IntMap::default(),
            recursive_rows_with_descendants: Vec::new(),
            expansion: RecursiveClearExpansion::default(),
        }
    }

    /// The chunks that replace `chunk`, or `None` if `chunk` holds no recursive `Clear` and is
    /// kept as is.
    ///
    /// The first returned chunk is `chunk` with its `Clear`s made flat, followed by one chunk
    /// per descendant with data.
    pub fn expand(&mut self, chunk: &Chunk) -> ChunkResult<Option<Vec<Chunk>>> {
        re_tracing::profile_function!();

        if let Some(flat_rows) = chunk.flat_clear_rows() {
            self.latest_clears
                .entry(chunk.entity_path().clone())
                .or_default()
                .add(&flat_rows, false);
        }

        let Some(recursive_rows) = chunk.recursive_clear_rows() else {
            return Ok(None);
        };

        self.latest_clears
            .entry(chunk.entity_path().clone())
            .or_default()
            .add(&recursive_rows, true);

        let clear_component = archetypes::Clear::descriptor_is_recursive().component;

        self.expansion.num_recursive_rows += recursive_rows.num_rows() as u64;

        let added_rows = recursive_rows.component_sliced(clear_component);
        let added_rows = with_flat_clears(&added_rows)?;

        let entities_with_data = &self.entities_with_data;
        let entity_path = chunk.entity_path();
        let descendants = self
            .descendants_per_entity
            .entry(entity_path.clone())
            .or_insert_with(|| {
                entities_with_data
                    .iter()
                    .filter(|path| {
                        path.is_descendant_of(entity_path)
                            && (entity_path.is_reserved() || !path.is_reserved())
                    })
                    .cloned()
                    .collect()
            });

        let mut chunks = Vec::with_capacity(1 + descendants.len());
        chunks.push(with_flat_clears(chunk)?);
        for descendant in descendants.iter() {
            chunks.push(added_rows.clone_with_new_entity_path(descendant.clone()));
            self.expansion.num_added_rows += added_rows.num_rows() as u64;
            self.entities_with_added_rows.insert(descendant.clone());
        }

        if !descendants.is_empty() {
            self.recursive_rows_with_descendants
                .push(recursive_rows.component_sliced(clear_component));
        }

        Ok(Some(chunks))
    }

    /// What the rewrite changed, once every chunk of the recording went through [`Self::expand`].
    pub fn finish(self) -> RecursiveClearExpansion {
        let Self {
            entities_with_data: _,
            descendants_per_entity: _,
            entities_with_added_rows,
            latest_clears,
            recursive_rows_with_descendants,
            mut expansion,
        } = self;

        let latest_flat_clears: IntMap<EntityPath, LatestFlatClears> = latest_clears
            .into_iter()
            .map(|(entity_path, latest_clears)| {
                (entity_path, latest_clears.into_latest_flat_clears())
            })
            .collect();

        for recursive_rows in &recursive_rows_with_descendants {
            if let Some(latest_clears) = latest_flat_clears.get(recursive_rows.entity_path()) {
                expansion.num_recursive_rows_with_later_flat_clear +=
                    latest_clears.num_rows_with_later_flat_clear(recursive_rows);
            }
        }
        expansion.num_entities_with_added_rows = entities_with_added_rows.len() as u64;

        expansion
    }
}

/// `chunk` with every value of its `Clear:is_recursive` column set to `false`.
///
/// The rows keep their [`RowId`]s, their order and their nulls.
/// A chunk without that column is returned as is.
///
/// Otherwise the returned chunk gets a new unique [`ChunkId`].
///
/// [`RowId`]: re_chunk::RowId
/// [`ChunkId`]: re_chunk::ChunkId
fn with_flat_clears(chunk: &Chunk) -> ChunkResult<Chunk> {
    let Some(column) = chunk
        .components()
        .get(archetypes::Clear::descriptor_is_recursive().component)
    else {
        return Ok(chunk.clone());
    };

    let (field, offsets, values, nulls) = column.list_array.clone().into_parts();
    let Some(values) = values.downcast_array_ref::<ArrowBooleanArray>() else {
        return Ok(chunk.clone());
    };
    let values = ArrowBooleanArray::new(
        ArrowBooleanBuffer::new_unset(values.len()),
        values.nulls().cloned(),
    );

    let mut flat = chunk.clone();
    flat.add_component(SerializedComponentColumn::new(
        ArrowListArray::new(field, offsets, Arc::new(values), nulls),
        column.descriptor.clone(),
    ))?;

    Ok(flat)
}

#[cfg(test)]
mod tests {
    use itertools::Itertools as _;
    use re_chunk::Span;
    use re_log_types::example_components::{MyPoint, MyPoints};
    use re_log_types::{TimePoint, Timeline};

    use super::*;

    fn frame(frame: i64) -> TimePoint {
        TimePoint::from_iter([(Timeline::new_sequence("frame"), frame)])
    }

    fn points_chunk(entity_path: &str, timepoint: TimePoint) -> anyhow::Result<Chunk> {
        Ok(Chunk::builder(entity_path)
            .with_component_batch(
                RowId::new(),
                timepoint,
                (MyPoints::descriptor_points(), &[MyPoint::new(1.0, 1.0)]),
            )
            .build()?)
    }

    /// A chunk with one `Clear` row per `(row id, timepoint, is recursive)`.
    fn clear_chunk(
        entity_path: &str,
        rows: impl IntoIterator<Item = (RowId, TimePoint, bool)>,
    ) -> anyhow::Result<Chunk> {
        let mut builder = Chunk::builder(entity_path);
        for (row_id, timepoint, is_recursive) in rows {
            builder =
                builder.with_archetype(row_id, timepoint, &archetypes::Clear::new(is_recursive));
        }
        Ok(builder.build()?)
    }

    /// Runs `chunks` through an expander that knows every entity of `chunks`, and returns the
    /// chunks that come out, in order.
    fn expand(chunks: &[Chunk]) -> anyhow::Result<(Vec<Chunk>, RecursiveClearExpansion)> {
        let mut expander =
            RecursiveClearExpander::new(chunks.iter().map(|chunk| chunk.entity_path().clone()));

        let mut out = Vec::new();
        for chunk in chunks {
            match expander.expand(chunk)? {
                Some(chunks) => out.extend(chunks),
                None => out.push(chunk.clone()),
            }
        }

        Ok((out, expander.finish()))
    }

    /// Every `Clear` row of `chunks`, per entity: its row id, whether it is static, and its
    /// index values.
    fn clear_rows(chunks: &[Chunk]) -> BTreeMap<EntityPath, Vec<(RowId, bool, TimePoint)>> {
        let clear_component = archetypes::Clear::descriptor_is_recursive().component;

        let mut rows: BTreeMap<EntityPath, Vec<_>> = BTreeMap::new();
        for chunk in chunks {
            let Some(list_array) = chunk.components().get_array(clear_component) else {
                continue;
            };
            assert_eq!(list_array.null_count(), 0, "test chunks only hold `Clear`s");
            for (row, row_id) in chunk.row_ids().enumerate() {
                let timepoint = TimePoint::from_iter(chunk.timelines().values().map(|column| {
                    (
                        *column.timeline(),
                        column.times().nth(row).expect("row is in bounds"),
                    )
                }));
                rows.entry(chunk.entity_path().clone()).or_default().push((
                    row_id,
                    chunk.is_static(),
                    timepoint,
                ));
            }
        }
        for rows in rows.values_mut() {
            rows.sort();
        }
        rows
    }

    fn num_rows(chunks: &[Chunk]) -> u64 {
        chunks.iter().map(|chunk| chunk.num_rows() as u64).sum()
    }

    #[test]
    fn chunks_without_recursive_clears_are_kept_as_is() -> anyhow::Result<()> {
        let mut expander = RecursiveClearExpander::new(["/a".into(), "/a/b".into()]);

        for chunk in [
            points_chunk("/a", frame(1))?,
            points_chunk("/a/b", frame(1))?,
            clear_chunk("/a", [(RowId::new(), frame(2), false)])?,
        ] {
            assert!(expander.expand(&chunk)?.is_none());
        }
        assert_eq!(expander.finish(), RecursiveClearExpansion::default());

        Ok(())
    }

    /// The descendants that have data get the clear, and nothing else does: not `/a/b`, which
    /// has no data, and not `/x`, which is not a descendant.
    #[test]
    fn only_descendants_with_data_get_a_clear() -> anyhow::Result<()> {
        let temporal = RowId::new();
        let static_row = RowId::new();
        let chunks = [
            points_chunk("/a", frame(1))?,
            points_chunk("/a/b/c", frame(1))?,
            points_chunk("/a/d", TimePoint::STATIC)?,
            points_chunk("/x", frame(1))?,
            clear_chunk("/a", [(temporal, frame(2), true)])?,
            clear_chunk("/a", [(static_row, TimePoint::STATIC, true)])?,
        ];

        let (expanded, expansion) = expand(&chunks)?;

        assert_eq!(
            expansion,
            RecursiveClearExpansion {
                num_recursive_rows: 2,
                num_added_rows: 4,
                num_entities_with_added_rows: 2,
                num_recursive_rows_with_later_flat_clear: 0,
            }
        );
        assert!(
            !expanded
                .iter()
                .any(|chunk| chunk.recursive_clear_rows().is_some())
        );

        let mut clears = vec![
            (temporal, false, frame(2)),
            (static_row, true, TimePoint::STATIC),
        ];
        clears.sort();
        assert_eq!(
            clear_rows(&expanded),
            BTreeMap::from_iter(
                ["/a", "/a/b/c", "/a/d"].map(|entity_path| (entity_path.into(), clears.clone()))
            )
        );

        assert_eq!(
            num_rows(&chunks) + expansion.num_added_rows,
            num_rows(&expanded),
            "no other row is added or lost"
        );

        Ok(())
    }

    /// A recursive `Clear` on `/` leaves `/__properties` alone, but one inside `/__properties`
    /// still reaches its descendants.
    #[test]
    fn reserved_namespaces_only_get_their_own_clears() -> anyhow::Result<()> {
        let on_root = RowId::new();
        let on_properties = RowId::new();
        let chunks = [
            points_chunk("/a", frame(1))?,
            points_chunk("/__properties/episode", frame(1))?,
            clear_chunk("/", [(on_root, frame(2), true)])?,
            clear_chunk("/__properties", [(on_properties, frame(3), true)])?,
        ];

        let (expanded, _expansion) = expand(&chunks)?;

        assert_eq!(
            clear_rows(&expanded),
            BTreeMap::from_iter([
                ("/".into(), vec![(on_root, false, frame(2))]),
                ("/a".into(), vec![(on_root, false, frame(2))]),
                (
                    "/__properties".into(),
                    vec![(on_properties, false, frame(3))]
                ),
                (
                    "/__properties/episode".into(),
                    vec![(on_properties, false, frame(3))]
                ),
            ])
        );

        Ok(())
    }

    /// The added rows come right after the chunk they were copied from, so that a stream keeps
    /// its order.
    #[test]
    fn added_chunks_follow_their_recursive_chunk() -> anyhow::Result<()> {
        let chunks = [
            points_chunk("/a/c", frame(1))?,
            points_chunk("/a/b", frame(1))?,
            clear_chunk("/a", [(RowId::new(), frame(2), true)])?,
            points_chunk("/x", frame(3))?,
        ];

        let (expanded, _expansion) = expand(&chunks)?;

        let entity_paths: Vec<String> = expanded
            .iter()
            .map(|chunk| chunk.entity_path().to_string())
            .collect();
        assert_eq!(entity_paths, ["/a/c", "/a/b", "/a", "/a/b", "/a/c", "/x"]);

        Ok(())
    }

    /// Only the recursive rows of a chunk are copied to the descendants.
    #[test]
    fn flat_rows_next_to_recursive_ones_stay_on_their_entity() -> anyhow::Result<()> {
        let flat = RowId::new();
        let recursive = RowId::new();
        let (expanded, expansion) = expand(&[
            points_chunk("/a/b", frame(1))?,
            clear_chunk("/a", [(flat, frame(2), false), (recursive, frame(3), true)])?,
        ])?;

        assert_eq!(
            expansion,
            RecursiveClearExpansion {
                num_recursive_rows: 1,
                num_added_rows: 1,
                num_entities_with_added_rows: 1,
                num_recursive_rows_with_later_flat_clear: 0,
            }
        );
        assert_eq!(
            clear_rows(&expanded),
            BTreeMap::from_iter([
                (
                    "/a".into(),
                    vec![(flat, false, frame(2)), (recursive, false, frame(3))]
                ),
                ("/a/b".into(), vec![(recursive, false, frame(3))]),
            ])
        );

        Ok(())
    }

    fn num_recursive_rows_with_later_flat_clear(
        clears: impl IntoIterator<Item = (TimePoint, bool)>,
    ) -> anyhow::Result<u64> {
        let mut chunks = vec![points_chunk("/a/b", frame(1))?];
        for (timepoint, is_recursive) in clears {
            chunks.push(clear_chunk(
                "/a",
                [(RowId::new(), timepoint, is_recursive)],
            )?);
        }

        let (_expanded, expansion) = expand(&chunks)?;

        Ok(expansion.num_recursive_rows_with_later_flat_clear)
    }

    /// Clears are logged in the order given, so a later one has a higher `RowId`.
    #[test]
    fn recursive_rows_with_a_later_flat_clear_are_counted() -> anyhow::Result<()> {
        let other = || TimePoint::from_iter([(Timeline::new_sequence("other"), 1)]);
        let both = |frame: i64, other: i64| {
            TimePoint::from_iter([
                (Timeline::new_sequence("frame"), frame),
                (Timeline::new_sequence("other"), other),
            ])
        };

        for (clears, expected) in [
            (vec![(frame(2), true), (frame(5), true)], 0),
            (vec![(frame(2), true), (frame(5), false)], 1),
            (vec![(frame(2), true), (frame(2), false)], 1),
            (vec![(frame(2), false), (frame(2), true)], 0),
            (vec![(frame(2), true), (other(), false)], 0),
            (vec![(both(2, 9), true), (both(1, 9), false)], 1),
            (vec![(both(2, 9), true), (both(1, 8), false)], 0),
            (vec![(TimePoint::STATIC, false), (frame(2), true)], 1),
            (vec![(TimePoint::STATIC, true), (frame(5), false)], 0),
            (
                vec![(TimePoint::STATIC, true), (TimePoint::STATIC, false)],
                1,
            ),
            (
                vec![(TimePoint::STATIC, false), (TimePoint::STATIC, true)],
                0,
            ),
            (
                vec![(frame(2), true), (frame(3), true), (frame(3), false)],
                2,
            ),
            (
                vec![(frame(2), true), (frame(5), false), (frame(5), true)],
                0,
            ),
            (
                vec![
                    (frame(2), true),
                    (frame(5), false),
                    (frame(5), true),
                    (frame(7), false),
                ],
                2,
            ),
            (
                vec![
                    (frame(2), true),
                    (TimePoint::STATIC, true),
                    (frame(5), false),
                ],
                0,
            ),
            (
                vec![
                    (TimePoint::STATIC, false),
                    (TimePoint::STATIC, true),
                    (frame(2), true),
                ],
                0,
            ),
            (
                vec![
                    (TimePoint::STATIC, true),
                    (TimePoint::STATIC, false),
                    (frame(2), true),
                ],
                2,
            ),
        ] {
            assert_eq!(
                num_recursive_rows_with_later_flat_clear(clears.clone())?,
                expected,
                "{clears:?}"
            );
        }

        Ok(())
    }

    #[test]
    fn a_later_flat_clear_is_not_counted_without_descendants() -> anyhow::Result<()> {
        let (_expanded, expansion) = expand(&[
            points_chunk("/a", frame(1))?,
            clear_chunk("/a", [(RowId::new(), frame(2), true)])?,
            clear_chunk("/a", [(RowId::new(), frame(5), false)])?,
        ])?;

        assert_eq!(expansion.num_recursive_rows_with_later_flat_clear, 0);

        Ok(())
    }

    /// A chunk whose rows cover every shape a `Clear:is_recursive` cell can have: several
    /// values, one value, a null row, an empty list, and null values.
    fn irregular_clear_chunk() -> anyhow::Result<Chunk> {
        let descriptor = archetypes::Clear::descriptor_is_recursive();
        let rows: [Option<Vec<Option<bool>>>; 7] = [
            Some(vec![Some(false), Some(true)]),
            Some(vec![Some(true)]),
            None,
            Some(vec![]),
            Some(vec![None]),
            Some(vec![Some(true), Some(false)]),
            Some(vec![None, Some(true)]),
        ];

        let mut builder = Chunk::builder("/a");
        for row in rows {
            let values = row.map(|values| Arc::new(ArrowBooleanArray::from(values)) as _);
            builder = builder.with_sparse_row(
                RowId::new(),
                TimePoint::STATIC,
                [(descriptor.clone(), values)],
            );
        }

        Ok(builder.build()?)
    }

    /// No value is `true` afterwards, and the shape of every cell is unchanged.
    #[test]
    fn with_flat_clears_keeps_the_shape_of_every_row() -> anyhow::Result<()> {
        let chunk = irregular_clear_chunk()?;
        let component = archetypes::Clear::descriptor_is_recursive().component;

        for chunk in [
            chunk.clone(),
            chunk.row_sliced_shallow(Span { start: 3, len: 4 }),
        ] {
            let flat = with_flat_clears(&chunk)?;

            assert!(flat.recursive_clear_rows().is_none());
            assert_eq!(
                flat.row_ids().collect_vec(),
                chunk.row_ids().collect_vec(),
                "row ids are kept"
            );
            assert_ne!(flat.id(), chunk.id());

            let before = chunk.components().get_array(component).expect("column");
            let after = flat.components().get_array(component).expect("column");
            assert_eq!(before.data_type(), after.data_type());
            for row in 0..chunk.num_rows() {
                assert_eq!(before.is_null(row), after.is_null(row));
                assert_eq!(before.value_length(row), after.value_length(row));
                let before = before.value(row);
                let after = after.value(row);
                let after = after
                    .downcast_array_ref::<ArrowBooleanArray>()
                    .expect("boolean values");
                assert_eq!(before.nulls(), after.nulls());
                assert_eq!(after.true_count(), 0);
            }
        }

        Ok(())
    }
}
