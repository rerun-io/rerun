use std::collections::BTreeMap;

use re_chunk_store::RowId;

/// What measured row heights depend on, besides the messages.
#[derive(Clone, Copy, PartialEq, re_byte_size::SizeBytes)]
pub struct RowHeightsKey {
    /// Layout identity of the rows. Row numbers change meaning when this does.
    pub layout: RowId,

    pub num_rows: usize,

    /// Width that the messages are wrapped to.
    pub body_width: f32,

    /// Changes when the shown rows change without a new layout.
    pub text_filter_hash: u64,
}

/// Heights of wrapped rows, learned as they are drawn.
///
/// Rows that were never drawn count as a single line, so that long logs stay cheap.
#[derive(Clone, PartialEq, Default, re_byte_size::SizeBytes)]
pub struct TextLogRowHeights {
    key: Option<RowHeightsKey>,

    /// Height beyond a single line. Only holds rows with more than one line.
    extra: BTreeMap<u64, f32>,

    /// Whether any height changed since [`Self::begin_frame`].
    changed: bool,
}

impl TextLogRowHeights {
    /// Forgets all heights if they were measured for something else.
    pub fn begin_frame(&mut self, key: RowHeightsKey) {
        self.changed = false;
        if self.key != Some(key) {
            self.key = Some(key);
            self.extra.clear();
        }
    }

    /// Height of all rows above `row` beyond a single line each.
    pub fn extra_above(&self, row: u64) -> f32 {
        self.extra.range(..row).map(|(_, extra)| extra).sum()
    }

    /// Returns whether the height changed.
    pub fn set_extra(&mut self, row: u64, extra: f32) -> bool {
        let changed = if extra <= 0.0 {
            self.extra.remove(&row).is_some()
        } else {
            self.extra.insert(row, extra) != Some(extra)
        };
        self.changed |= changed;
        changed
    }

    pub fn changed(&self) -> bool {
        self.changed
    }
}

#[test]
fn heights_add_up_and_reset() {
    let key = RowHeightsKey {
        layout: RowId::ZERO,
        num_rows: 10,
        body_width: 100.0,
        text_filter_hash: 0,
    };
    let mut heights = TextLogRowHeights::default();
    heights.begin_frame(key);
    assert!(heights.set_extra(2, 20.0));
    assert!(!heights.set_extra(2, 20.0));
    assert!(heights.set_extra(5, 30.0));
    assert_eq!(heights.extra_above(2), 0.0);
    assert_eq!(heights.extra_above(3), 20.0);
    assert_eq!(heights.extra_above(10), 50.0);

    heights.begin_frame(key);
    assert_eq!(heights.extra_above(10), 50.0);
    heights.begin_frame(RowHeightsKey {
        body_width: 200.0,
        ..key
    });
    assert_eq!(heights.extra_above(10), 0.0);
}
