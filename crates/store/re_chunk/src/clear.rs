//! Finding the recursive and the flat [`Clear`]s of a chunk.
//!
//! [`Clear`]: re_types_core::archetypes::Clear

use arrow::array::{Array as _, BooleanArray as ArrowBooleanArray, Int32Array as ArrowInt32Array};
use itertools::Itertools as _;
use re_arrow_util::ArrowArrayDowncastRef as _;
use re_types_core::archetypes;

use crate::Chunk;

impl Chunk {
    /// The index of every row that holds a [`Clear`], and whether that `Clear` is recursive.
    ///
    /// See [`Self::recursive_clear_rows`] for what counts as recursive.
    ///
    /// [`Clear`]: archetypes::Clear
    fn clear_row_indices(&self) -> impl Iterator<Item = (usize, bool)> + '_ {
        let list_array = self
            .components()
            .get_array(archetypes::Clear::descriptor_is_recursive().component);
        let values = list_array.and_then(|list_array| {
            list_array
                .values()
                .downcast_array_ref::<ArrowBooleanArray>()
        });

        Option::zip(list_array, values)
            .into_iter()
            .flat_map(|(list_array, values)| {
                // Offsets index into the full values buffer, which a sliced chunk keeps whole:
                // positions in `values` are not row indices.
                list_array
                    .offsets()
                    .iter()
                    .tuple_windows()
                    .enumerate()
                    .filter(|(row, _)| list_array.is_valid(*row))
                    .map(move |(row, (&start, &end))| {
                        let first = start as usize;
                        let is_recursive =
                            start < end && values.is_valid(first) && values.value(first);
                        (row, is_recursive)
                    })
            })
    }

    fn rows_at(&self, rows: impl Iterator<Item = usize>) -> Option<Self> {
        let indices = ArrowInt32Array::from(
            rows.map(|row| {
                // Can't fail: Arrow list offsets are 32 bits.
                #[expect(clippy::cast_possible_wrap)]
                {
                    row as i32
                }
            })
            .collect_vec(),
        );

        (!indices.is_empty()).then(|| self.taken(&indices))
    }

    /// The rows of this chunk that hold a recursive [`Clear`], with all their columns.
    ///
    /// A row is recursive when the first value of its `Clear:is_recursive` cell is `true`.
    /// Null rows, empty lists and null values are not.
    ///
    /// Returns `None` if no row is recursive, which includes a chunk without a
    /// `Clear:is_recursive` column.
    ///
    /// [`Clear`]: archetypes::Clear
    pub fn recursive_clear_rows(&self) -> Option<Self> {
        self.rows_at(
            self.clear_row_indices()
                .filter_map(|(row, is_recursive)| is_recursive.then_some(row)),
        )
    }

    /// Whether any row of this chunk holds a recursive [`Clear`].
    ///
    /// See [`Self::recursive_clear_rows`] for what counts as recursive.
    ///
    /// [`Clear`]: archetypes::Clear
    pub fn has_recursive_clear(&self) -> bool {
        self.clear_row_indices()
            .any(|(_row, is_recursive)| is_recursive)
    }

    /// The rows of this chunk that hold a [`Clear`] that is not recursive, with all their columns.
    ///
    /// These are the rows whose `Clear:is_recursive` cell is not null, and that
    /// [`Self::recursive_clear_rows`] leaves out.
    ///
    /// [`Clear`]: archetypes::Clear
    pub fn flat_clear_rows(&self) -> Option<Self> {
        self.rows_at(
            self.clear_row_indices()
                .filter_map(|(row, is_recursive)| (!is_recursive).then_some(row)),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use re_log_types::{EntityPath, TimePoint};
    use re_span::Span;

    use super::*;
    use crate::RowId;

    /// A chunk whose rows cover every shape a `Clear:is_recursive` cell can have.
    fn irregular_clear_chunk() -> anyhow::Result<(Chunk, [RowId; 7])> {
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

        let row_ids = rows.each_ref().map(|_| RowId::new());
        let mut builder = Chunk::builder(EntityPath::root());
        for (row_id, row) in std::iter::zip(row_ids, rows) {
            let values = row.map(|values| Arc::new(ArrowBooleanArray::from(values)) as _);
            builder =
                builder.with_sparse_row(row_id, TimePoint::STATIC, [(descriptor.clone(), values)]);
        }

        Ok((builder.build()?, row_ids))
    }

    fn recursive_row_ids(chunk: &Chunk) -> Option<Vec<RowId>> {
        chunk
            .recursive_clear_rows()
            .map(|chunk| chunk.row_ids().collect_vec())
    }

    /// Only a row's first value decides, and null rows, empty lists and null values are not recursive.
    #[test]
    fn recursive_clear_rows_of_irregular_rows() -> anyhow::Result<()> {
        let (chunk, row_ids) = irregular_clear_chunk()?;

        let list_array = chunk
            .components()
            .get_array(archetypes::Clear::descriptor_is_recursive().component)
            .expect("the chunk has a Clear:is_recursive column");
        assert!(list_array.is_null(2), "row 2 should be a null row");
        assert!(
            list_array.is_valid(3) && list_array.value_length(3) == 0,
            "row 3 should be an empty list, not a null row"
        );
        assert!(
            list_array.value_length(4) == 1 && list_array.value(4).is_null(0),
            "row 4 should hold a single null value"
        );

        assert_eq!(
            recursive_row_ids(&chunk),
            Some(vec![row_ids[1], row_ids[5]])
        );
        assert!(chunk.has_recursive_clear());
        assert_eq!(
            chunk
                .flat_clear_rows()
                .map(|chunk| chunk.row_ids().collect_vec()),
            Some(vec![row_ids[0], row_ids[3], row_ids[4], row_ids[6]]),
            "the null row holds no clear at all"
        );
        for (rows, expected) in [
            (Span { start: 0, len: 1 }, None),
            (Span { start: 1, len: 2 }, Some(vec![row_ids[1]])),
            (Span { start: 2, len: 3 }, None),
            (Span { start: 3, len: 4 }, Some(vec![row_ids[5]])),
        ] {
            let sliced = chunk.row_sliced_shallow(rows);
            assert_eq!(recursive_row_ids(&sliced), expected, "{rows:?}");
        }

        Ok(())
    }
}
