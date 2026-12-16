//! Phase A: walk the file, resolve and validate the file-wide row count, and
//! build the owned emission plan the streaming iterator consumes.

use arrow::buffer::ScalarBuffer;
use itertools::Itertools as _;
use re_chunk::{EntityPath, Timeline};
use re_log_types::{EntityPathPart, TimeType};

use crate::config::{Hdf5Config, IndexType};
use crate::convert;
use crate::error::{Hdf5Error, RowIndexKind};
use crate::walk::{self, DatasetDesc, H5Path, IgnoreSet, Walk};

/// The entity under which HDF5 attributes are emitted as static components.
const HDF5_PROPERTIES_PART: &str = "__hdf5_properties";

/// One self-contained unit of emission, described by owned data only.
pub(crate) enum EmitUnit {
    /// One object's attributes → one static chunk.
    Attributes {
        entity: EntityPath,
        attrs: Vec<(String, hdf5_pure::AttrValue)>,
    },

    /// A group's 0-D datasets → one static chunk.
    StaticScalars {
        entity: EntityPath,
        datasets: Vec<DatasetDesc>,
    },

    /// A group's row-aligned datasets → timed chunks (row-windowed).
    Data {
        entity: EntityPath,
        datasets: Vec<DatasetDesc>,
    },
}

/// The shared file-wide index and its full time buffer.
pub(crate) struct PlannedTimeline {
    pub timeline: Timeline,
    pub times: ScalarBuffer<i64>,

    /// Whether `times` is sorted, checked once here: every emitted window is a
    /// contiguous slice of it, and a slice of a sorted buffer is sorted, so
    /// windows can assert sortedness without re-scanning.
    pub is_sorted: bool,
}

pub(crate) struct Hdf5Plan {
    pub units: Vec<EmitUnit>,

    /// `Some` iff any `Data` unit exists.
    pub timeline: Option<PlannedTimeline>,
}

/// Resolved file-wide row count and the consumed index dataset, if any.
struct RowResolution {
    /// `None` when the file has no loadable non-scalar dataset (only scalars/attrs).
    row_count: Option<u64>,

    /// What defined the row count, for the `RowAlignment` error message.
    kind: RowIndexKind,

    /// The index dataset; it is consumed and not emitted as data.
    index_path: Option<H5Path>,
}

/// Walk + resolve/validate + read the index + assemble emission units.
pub(crate) fn build_plan(
    file: &hdf5_pure::File,
    config: &Hdf5Config,
) -> Result<Hdf5Plan, Hdf5Error> {
    re_tracing::profile_function!();

    let root = resolve_root_group(file, config)?;
    let ignore = IgnoreSet::new(&root, &config.ignore_datasets);
    let walked = walk::walk(file, &root, &ignore)?;
    warn_unsupported(&walked);

    let resolution = resolve_rows(&walked, config, &root)?;
    check_alignment(&walked, &resolution, &root)?;

    let timeline = build_timeline(file, config, &resolution)?;
    let units = build_units(walked, &resolution, &root, &config.entity_path_prefix);

    Ok(Hdf5Plan { units, timeline })
}

/// Metadata-only structural validation (no data reads, no timeline build).
pub(crate) fn validate_with_file(
    file: &hdf5_pure::File,
    config: &Hdf5Config,
) -> Result<(), Hdf5Error> {
    re_tracing::profile_function!();

    let root = resolve_root_group(file, config)?;
    let ignore = IgnoreSet::new(&root, &config.ignore_datasets);
    let walked = walk::walk(file, &root, &ignore)?;
    let resolution = resolve_rows(&walked, config, &root)?;
    check_alignment(&walked, &resolution, &root)
}

/// Resolve `config.root_group` — the group everything is scoped to, as if it
/// were the file root — validating that it exists and is a group.
fn resolve_root_group(file: &hdf5_pure::File, config: &Hdf5Config) -> Result<H5Path, Hdf5Error> {
    let Some(root_group) = &config.root_group else {
        return Ok(H5Path::root());
    };
    let root = H5Path::root().join(root_group);
    if root.is_root() {
        return Ok(root);
    }

    // Discriminate group vs dataset the same way `read_attributes` does:
    // `File::dataset` succeeds only for datasets and fails with `NotADataset`
    // for a resolvable non-dataset object (i.e. a group).
    match file.dataset(&root.as_hdf5()) {
        Ok(_) => Err(Hdf5Error::RootGroupNotAGroup {
            path: root_group.clone(),
        }),
        Err(hdf5_pure::Error::NotADataset(_)) => Ok(root),
        Err(_) => Err(Hdf5Error::RootGroupNotFound {
            path: root_group.clone(),
        }),
    }
}

/// One warning per kind of dropped object, each listing every path, so a file of
/// unsupported types does not flood the log.
fn warn_unsupported(walked: &Walk) {
    let datasets = walked
        .datasets
        .iter()
        .filter(|dataset| !convert::supported_dtype(&dataset.dtype))
        .map(|dataset| format!("{} ({})", dataset.path, dataset.dtype))
        .join(", ");

    if !datasets.is_empty() {
        re_log::warn!("Ignoring HDF5 datasets with unsupported element types: {datasets}");
    }

    let attrs = walked
        .attrs
        .iter()
        .flat_map(|object| {
            object
                .attrs
                .iter()
                .filter(|(_name, value)| !convert::supported_attr(value))
                .map(|(name, value)| format!("{}:{name} ({})", object.path, value.type_name()))
        })
        .join(", ");

    if !attrs.is_empty() {
        re_log::warn!("Ignoring HDF5 attributes of unsupported type: {attrs}");
    }
}

/// True for the datasets that must align to the file-wide row count: loaded
/// (supported dtype), non-scalar, and not the consumed index.
fn is_aligned_data(dataset: &DatasetDesc, index_path: Option<&H5Path>) -> bool {
    !dataset.shape.is_empty()
        && convert::supported_dtype(&dataset.dtype)
        && Some(&dataset.path) != index_path
}

/// Resolve the file-wide row count (metadata only).
fn resolve_rows(
    walked: &Walk,
    config: &Hdf5Config,
    root: &H5Path,
) -> Result<RowResolution, Hdf5Error> {
    if let Some(index) = &config.index_column {
        let target = root.join(&index.path);
        let desc = walked
            .datasets
            .iter()
            .find(|dataset| dataset.path == target)
            .ok_or_else(|| Hdf5Error::IndexNotFound {
                path: index.path.clone(),
            })?;

        if desc.shape.len() != 1 {
            return Err(Hdf5Error::IndexNotOneDimensional {
                path: index.path.clone(),
                shape: desc.shape.clone(),
            });
        }
        if !convert::is_numeric_dtype(&desc.dtype) {
            return Err(Hdf5Error::IndexNotNumeric {
                path: index.path.clone(),
                dtype: desc.dtype.to_string(),
            });
        }

        Ok(RowResolution {
            row_count: Some(desc.shape[0]),
            kind: RowIndexKind::IndexColumn,
            index_path: Some(desc.path.clone()),
        })
    } else {
        // The reference row count is the first loaded non-scalar dataset's, in
        // deterministic walk order; disagreements surface as alignment offenders.
        let reference = walked
            .datasets
            .iter()
            .find(|dataset| is_aligned_data(dataset, None));

        Ok(RowResolution {
            row_count: reference.map(|dataset| dataset.shape[0]),
            kind: RowIndexKind::RowIndexTimeline,
            index_path: None,
        })
    }
}

/// Every loaded, non-scalar, non-index dataset must have `shape[0] == row_count`.
fn check_alignment(
    walked: &Walk,
    resolution: &RowResolution,
    root: &H5Path,
) -> Result<(), Hdf5Error> {
    let Some(expected) = resolution.row_count else {
        return Ok(());
    };

    let offenders = walked
        .datasets
        .iter()
        .filter(|dataset| is_aligned_data(dataset, resolution.index_path.as_ref()))
        .filter(|dataset| dataset.shape[0] != expected)
        .map(|dataset| {
            // Root-relative, so an offender can be pasted into `ignore_datasets` as-is.
            let path = dataset
                .path
                .relative_to(root)
                .expect("walked paths are under the root group");
            format!("{} (shape {:?})", path, dataset.shape)
        })
        .join(", ");

    if offenders.is_empty() {
        Ok(())
    } else {
        Err(Hdf5Error::RowAlignment {
            kind: resolution.kind,
            expected,
            offenders,
        })
    }
}

/// Build the shared file-wide timeline and its full time buffer.
fn build_timeline(
    file: &hdf5_pure::File,
    config: &Hdf5Config,
    resolution: &RowResolution,
) -> Result<Option<PlannedTimeline>, Hdf5Error> {
    if let (Some(index), Some(path)) = (&config.index_column, &resolution.index_path) {
        let time_type = match index.index_type {
            IndexType::Timestamp(_) => TimeType::TimestampNs,
            IndexType::Duration(_) => TimeType::DurationNs,
            IndexType::Sequence => TimeType::Sequence,
        };
        // The index dataset's leaf name is its natural timeline name.
        let leaf = path.leaf().expect("the index path is never the root");
        let timeline_name = re_chunk::TimelineName::try_new(leaf)
            .map_err(|source| Hdf5Error::invalid_timeline_name(leaf, source))?;
        let times = convert::read_index_to_ns(file, path, index.index_type)?;
        let is_sorted = times.array_windows().all(|[a, b]| a <= b);
        Ok(Some(PlannedTimeline {
            timeline: Timeline::new(timeline_name, time_type),
            times,
            is_sorted,
        }))
    } else if let Some(row_count) = resolution.row_count {
        #[expect(clippy::cast_possible_wrap)]
        let times: Vec<i64> = (0..row_count as i64).collect();
        Ok(Some(PlannedTimeline {
            timeline: Timeline::new("row_index", TimeType::Sequence),
            times: ScalarBuffer::from(times),
            is_sorted: true, // sorted by construction
        }))
    } else {
        Ok(None)
    }
}

/// Assemble emission units: attributes first, then per group its timed
/// (`Data`) and static-scalar datasets. The consumed index dataset, unsupported
/// dtypes and unsupported attribute types are dropped; empty units are skipped.
///
/// Entity paths are relative to `root` (the root group acts as `/`).
fn build_units(
    walked: Walk,
    resolution: &RowResolution,
    root: &H5Path,
    entity_path_prefix: &EntityPath,
) -> Vec<EmitUnit> {
    let relative = |path: &H5Path| {
        path.relative_to(root)
            .expect("walked paths are under the root group")
    };

    let mut units = Vec::new();

    for attr in walked.attrs {
        let attrs: Vec<(String, hdf5_pure::AttrValue)> = attr
            .attrs
            .into_iter()
            .filter(|(_name, value)| convert::supported_attr(value))
            .collect();
        if attrs.is_empty() {
            continue;
        }
        units.push(EmitUnit::Attributes {
            entity: props_entity(entity_path_prefix, &relative(&attr.path)),
            attrs,
        });
    }

    // Datasets of the same group are contiguous in walk order.
    for (group_path, group_datasets) in &walked
        .datasets
        .into_iter()
        .chunk_by(|dataset| dataset.path.parent())
    {
        let (scalars, data): (Vec<DatasetDesc>, Vec<DatasetDesc>) = group_datasets
            .filter(|dataset| convert::supported_dtype(&dataset.dtype))
            .filter(|dataset| Some(&dataset.path) != resolution.index_path.as_ref())
            .partition(|dataset| dataset.shape.is_empty());

        let entity = entity_for(entity_path_prefix, &relative(&group_path));
        if !data.is_empty() {
            units.push(EmitUnit::Data {
                entity: entity.clone(),
                datasets: data,
            });
        }
        if !scalars.is_empty() {
            units.push(EmitUnit::StaticScalars {
                entity,
                datasets: scalars,
            });
        }
    }

    units
}

// Entity construction is escaping-safe: raw HDF5 names go through
// `EntityPathPart::new`, never string concatenation.

fn entity_for(prefix: &EntityPath, path: &H5Path) -> EntityPath {
    prefix.join(&EntityPath::new(
        path.segments().map(EntityPathPart::new).collect(),
    ))
}

fn props_entity(prefix: &EntityPath, path: &H5Path) -> EntityPath {
    let mut parts = vec![EntityPathPart::new(HDF5_PROPERTIES_PART)];
    parts.extend(path.segments().map(EntityPathPart::new));
    prefix.join(&EntityPath::new(parts))
}
