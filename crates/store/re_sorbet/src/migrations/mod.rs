#![expect(non_snake_case)]

//! These are the migrations that are introduced for each Sorbet version.
//!
//! When you introduce a breaking change, these are the steps:
//! * Bump [`SorbetSchema::METADATA_VERSION`]
//! * Add a new `mod vX_Y_Z__to__vX_Y_W`

use std::cmp::Ordering;

use arrow::array::RecordBatch;
use arrow::datatypes::{Schema, SchemaRef};

use crate::{BatchType, SorbetSchema};

mod make_list_arrays;

// We introduce artificial versions here for consistency. `v0_0_1` corresponds to
// Rerun versions pre-`v0.23` and `v0_0_2` corresponds to Rerun version
// `v0.23`. Starting with Rerun `v0.24`, we will track the Sorbet version
// separately, starting at `v0.1.0`.

mod v0_0_1__to__v0_0_2;
mod v0_0_2__to__v0_1_0;
mod v0_1_0__to__v0_1_1;
mod v0_1_1__to__v0_1_2;
mod v0_1_2__to__v0_1_3;
mod v0_1_3__to__v0_1_4;
mod v0_1_4__to__v0_1_5;
mod v0_1_5__to__v0_1_6;

/// This trait needs to be implemented by any new migrations. It ensures that
/// all migrations adhere to the same contract.
trait Migration {
    /// The Sorbet version that the record batch should currently have.
    const SOURCE_VERSION: semver::Version;

    /// The Sorbet version for the result of the migration.
    const TARGET_VERSION: semver::Version;

    /// Migrates a record batch from one Sorbet version to the next.
    fn migrate(batch: RecordBatch) -> RecordBatch;

    /// Migrates the data of an RRD manifest whose chunks are at [`Self::SOURCE_VERSION`].
    ///
    /// The per-component index columns of a manifest are named after the components of its chunks.
    /// A migration that renames a component renames these columns here.
    fn migrate_rrd_manifest(batch: RecordBatch) -> RecordBatch {
        batch
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not parse 'sorbet:version: {value}': {err}")]
    InvalidSemVer { value: String, err: semver::Error },
}

/// The Sorbet version that corresponds to this schema.
fn get_or_guess_version(schema: &Schema) -> Result<semver::Version, Error> {
    if let Some(version_found) = schema.metadata().get(SorbetSchema::METADATA_KEY_VERSION) {
        // This is the happy path going forward.
        semver::Version::parse(version_found).map_err(|err| Error::InvalidSemVer {
            value: version_found.to_owned(),
            err,
        })
    } else {
        // The record batch does not have a sorbet version metadata.
        // Rerun DB schemas currently come without metadata,
        // so we need to run the full migration just in case.
        // TODO(RR-2175): Always include version metadata in redap

        // This means earlier than Rerun `v0.24`.
        re_log::debug_once!("Encountered batch without 'sorbet:version' metadata.");

        if schema
            .metadata()
            .keys()
            .any(|key| key.starts_with("rerun."))
        {
            re_log::debug_once!(
                "Found 'rerun.' prefixed metadata. This means Rerun `v0.23` or earlier."
            );
            Ok(semver::Version::new(0, 0, 1))
        } else if schema.metadata().get("rerun:version").is_some() {
            re_log::debug_once!(
                "Found 'rerun:' prefixed metadata. This means 'nightly' between 'v0.23' and 'v0.24'."
            );
            // The migration code from `v0.0.2` to `v0.1.0` should be able handle this.
            Ok(semver::Version::new(0, 0, 2))
        } else {
            Ok(semver::Version::new(0, 0, 1))
        }
    }
}

fn maybe_apply<M: Migration>(
    batch_version: &semver::Version,
    mut batch: RecordBatch,
) -> RecordBatch {
    if batch_version < &M::TARGET_VERSION {
        re_log::debug_once!(
            "Migrating record batch from Sorbet 'v{batch_version}' to 'v{}'.",
            M::TARGET_VERSION
        );
        batch = M::migrate(batch);
        batch
            .schema_metadata_mut()
            .insert("sorbet:version".to_owned(), M::TARGET_VERSION.to_string());
    }
    batch
}

/// Migrate a sorbet record batch of unknown version to the latest version.
#[tracing::instrument(level = "trace", skip_all)]
pub fn migrate_record_batch(mut batch: RecordBatch, batch_type: BatchType) -> RecordBatch {
    batch = migrate_record_batch_impl(batch);

    match batch_type {
        BatchType::Chunk => make_list_arrays::make_all_data_columns_list_arrays(&batch),
        BatchType::Dataframe => batch,
    }
}

fn migrate_record_batch_impl(mut batch: RecordBatch) -> RecordBatch {
    re_tracing::profile_function!();

    batch = match get_or_guess_version(batch.schema_ref()) {
        Ok(batch_version) => match batch_version.cmp(&SorbetSchema::METADATA_VERSION) {
            Ordering::Equal => {
                // Provide this code path as an early out to avoid unnecessary comparisons.
                re_log::trace!("Batch version matches Sorbet version ({batch_version})");
                batch
            }
            Ordering::Less => {
                let first_supported = v0_0_1__to__v0_0_2::Migration::SOURCE_VERSION;
                if batch_version < first_supported {
                    re_log::warn_once!(
                        "Sorbet version 'v{batch_version}' is to old. Only versions '>={first_supported}' are supported."
                    );
                } else {
                    re_log::debug_once!("Performing migrations from {batch_version}…");
                    batch = maybe_apply::<v0_0_1__to__v0_0_2::Migration>(&batch_version, batch);
                    batch = maybe_apply::<v0_0_2__to__v0_1_0::Migration>(&batch_version, batch);
                    batch = maybe_apply::<v0_1_0__to__v0_1_1::Migration>(&batch_version, batch);
                    batch = maybe_apply::<v0_1_1__to__v0_1_2::Migration>(&batch_version, batch);
                    batch = maybe_apply::<v0_1_2__to__v0_1_3::Migration>(&batch_version, batch);
                    batch = maybe_apply::<v0_1_3__to__v0_1_4::Migration>(&batch_version, batch);
                    batch = maybe_apply::<v0_1_4__to__v0_1_5::Migration>(&batch_version, batch);
                    batch = maybe_apply::<v0_1_5__to__v0_1_6::Migration>(&batch_version, batch);
                }
                batch
            }
            Ordering::Greater => {
                re_log::warn_once!(
                    "Found Sorbet version 'v{batch_version}' that is newer then current supported version 'v{}'. Consider updating Rerun!",
                    SorbetSchema::METADATA_VERSION
                );
                batch
            }
        },
        Err(err) => {
            re_log::error_once!("Skipping migrations due to error: {err}");
            batch
        }
    };

    batch
}

/// Migrate a sorbet schema of unknown version to the latest version.
#[tracing::instrument(level = "debug", skip_all)]
pub fn migrate_schema_ref(schema: SchemaRef) -> SchemaRef {
    re_tracing::profile_function!();
    if get_or_guess_version(&schema).is_ok_and(|v| v == SorbetSchema::METADATA_VERSION) {
        return schema;
    }
    migrate_record_batch_impl(RecordBatch::new_empty(schema)).schema()
}

fn maybe_apply_to_rrd_manifest<M: Migration>(
    version: &semver::Version,
    data: RecordBatch,
) -> RecordBatch {
    if version < &M::TARGET_VERSION {
        M::migrate_rrd_manifest(data)
    } else {
        data
    }
}

/// Migrate the data of an RRD manifest to the latest Sorbet version.
///
/// The Sorbet version comes from `raw_sorbet_schema`, the Sorbet schema of the manifest before migration.
#[tracing::instrument(level = "debug", skip_all)]
pub fn migrate_rrd_manifest_data(raw_sorbet_schema: &SchemaRef, data: RecordBatch) -> RecordBatch {
    re_tracing::profile_function!();

    let version = match get_or_guess_version(raw_sorbet_schema) {
        Ok(version) => version,
        Err(err) => {
            re_log::error_once!("Skipping RRD manifest migrations due to error: {err}");
            return data;
        }
    };

    let mut data = data;
    data = maybe_apply_to_rrd_manifest::<v0_0_1__to__v0_0_2::Migration>(&version, data);
    data = maybe_apply_to_rrd_manifest::<v0_0_2__to__v0_1_0::Migration>(&version, data);
    data = maybe_apply_to_rrd_manifest::<v0_1_0__to__v0_1_1::Migration>(&version, data);
    data = maybe_apply_to_rrd_manifest::<v0_1_1__to__v0_1_2::Migration>(&version, data);
    data = maybe_apply_to_rrd_manifest::<v0_1_2__to__v0_1_3::Migration>(&version, data);
    data = maybe_apply_to_rrd_manifest::<v0_1_3__to__v0_1_4::Migration>(&version, data);
    data = maybe_apply_to_rrd_manifest::<v0_1_4__to__v0_1_5::Migration>(&version, data);
    data = maybe_apply_to_rrd_manifest::<v0_1_5__to__v0_1_6::Migration>(&version, data);
    data
}
