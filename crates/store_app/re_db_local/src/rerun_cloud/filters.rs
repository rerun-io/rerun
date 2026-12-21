use arrow::array::BooleanArray;
use arrow::record_batch::RecordBatch;
use re_protos::cloud::v1alpha1::ext::{ScanDatasetManifestDataframe, ScanSegmentTableDataframe};
use re_protos::cloud::v1alpha1::{
    LayerNameFilter, SegmentIdFilter, layer_name_filter, segment_id_filter,
};
use tonic::Status;

pub fn apply_segment_id_filter(
    batch: RecordBatch,
    filter: Option<&SegmentIdFilter>,
) -> tonic::Result<RecordBatch> {
    let Some(filter) = filter else {
        return Ok(batch);
    };
    let Some(strategy) = filter.strategy.as_ref() else {
        return Ok(batch);
    };
    let (ids, scan_only) = match strategy {
        segment_id_filter::Strategy::ScanOnly(ids) => (&ids.segment_ids, true),
        segment_id_filter::Strategy::Skip(ids) => (&ids.segment_ids, false),
    };

    let segment_ids = ScanSegmentTableDataframe::COLUMN_RERUN_SEGMENT_ID
        .extract(&batch)
        .map_err(|err| Status::internal(err.to_string()))?;
    let mask = membership_mask(segment_ids.iter(), ids, scan_only);

    arrow::compute::filter_record_batch(&batch, &mask)
        .map_err(|err| Status::internal(format!("Unable to apply segment ID filter: {err:#}")))
}

pub fn apply_layer_name_filter(
    batch: RecordBatch,
    filter: Option<&LayerNameFilter>,
) -> tonic::Result<RecordBatch> {
    let Some(filter) = filter else {
        return Ok(batch);
    };
    let Some(strategy) = filter.strategy.as_ref() else {
        return Ok(batch);
    };
    let (names, scan_only) = match strategy {
        layer_name_filter::Strategy::ScanOnly(names) => (&names.layer_names, true),
        layer_name_filter::Strategy::Skip(names) => (&names.layer_names, false),
    };

    let layer_names = ScanDatasetManifestDataframe::COLUMN_RERUN_LAYER_NAME
        .extract(&batch)
        .map_err(|err| Status::internal(err.to_string()))?;
    let mask = membership_mask(layer_names.iter(), names, scan_only);

    arrow::compute::filter_record_batch(&batch, &mask)
        .map_err(|err| Status::internal(format!("Unable to apply layer name filter: {err:#}")))
}

/// Keeps a row when whether `values` lists it matches `scan_only`.
fn membership_mask<'a>(
    column: impl Iterator<Item = &'a str>,
    values: &[String],
    scan_only: bool,
) -> BooleanArray {
    let values = values
        .iter()
        .map(String::as_str)
        .collect::<ahash::HashSet<_>>();
    column
        .map(|value| values.contains(value) == scan_only)
        .collect()
}
