//! Programmatic access to the `.rrd`/`.rbl` manipulations offered by the `rerun rrd` CLI.

mod recursive_clears;

use std::collections::HashMap;
use std::io::{Seek as _, Write as _};
use std::path::Path;

use anyhow::Context as _;
use re_chunk::Chunk;
use re_chunk_store::{ChunkStoreConfig, CompactionOptions};
use re_entity_db::EntityDb;
use re_log_msg::LogMsg;
use re_log_types::{StoreId, StoreKind};
use re_types_core::archetypes;

pub use re_chunk_store::OptimizationProfile;

use self::recursive_clears::RecursiveClearExpander;
pub use self::recursive_clears::RecursiveClearExpansion;

/// The [`CompactionOptions::is_start_of_gop`] callback, backed by `re_video`.
#[cfg(feature = "video")]
pub(crate) fn gop_detector() -> re_chunk_store::IsStartOfGop {
    std::sync::Arc::new(|data, codec| {
        re_video::is_start_of_gop(data, codec.into()).map_err(|err| anyhow::anyhow!(err))
    })
}

/// Turn an [`OptimizationProfile`] into the options the chunk store expects.
///
/// `fix_keyframe` is left off, since it discards user-supplied keyframe labels rather than
/// validating them.
fn compaction_options(profile: &OptimizationProfile) -> CompactionOptions {
    let mut config = profile.to_chunk_store_config();

    // This is a headless operation: there is nobody to notify, and running subscribers would just
    // (massively) slow us down.
    config.enable_changelog = false;

    CompactionOptions {
        config,
        num_extra_passes: Some(profile.num_extra_passes as usize),
        is_start_of_gop: cfg_select! {
            feature = "video" => profile.gop_batching.then(gop_detector),
            _ => None,
        },
        split_size_ratio: profile.split_size_ratio,
        fix_keyframe: false,
    }
}

/// Optimize an `.rrd`/`.rbl` stream by reshaping its chunks, and write the result to `rrd_out`.
///
/// The entire recording is held in memory for the duration of the call. `rrd_out` is flushed
/// before returning, but nothing is written to it before the input has been read in full.
pub fn optimize(
    rrd_in: impl std::io::Read,
    mut rrd_out: impl std::io::Write,
    profile: &OptimizationProfile,
) -> anyhow::Result<EncodeStats> {
    let options = compaction_options(profile);

    let entity_dbs = load_and_compact(rrd_in, &options)?;

    let stats = encode_entity_dbs(&entity_dbs, &mut rrd_out)?;
    rrd_out.flush().context("couldn't flush output")?;

    Ok(stats)
}

/// Optimize the contents of an existing `.rrd`/`.rbl` file by reshaping its chunks, and write the
/// result to `path_to_output_rrd`.
pub fn optimize_file(
    path_to_input_rrd: impl AsRef<Path>,
    path_to_output_rrd: impl AsRef<Path>,
    profile: &OptimizationProfile,
) -> anyhow::Result<EncodeStats> {
    let path_to_input_rrd = path_to_input_rrd.as_ref();
    let path_to_output_rrd = path_to_output_rrd.as_ref();
    let options = compaction_options(profile);

    let rrd_in = std::fs::File::open(path_to_input_rrd)
        .with_context(|| format!("couldn't open file. File path: {path_to_input_rrd:?}"))?;
    let entity_dbs = load_and_compact(rrd_in, &options)
        .with_context(|| format!("couldn't read file. File path: {path_to_input_rrd:?}"))?;

    let mut rrd_out = std::io::BufWriter::new(
        std::fs::File::create(path_to_output_rrd)
            .with_context(|| format!("couldn't create file. File path: {path_to_output_rrd:?}"))?,
    );
    let stats = encode_entity_dbs(&entity_dbs, &mut rrd_out)?;
    rrd_out.flush().context("couldn't flush output")?;

    Ok(stats)
}

/// Decode a stream into one [`EntityDb`] per store, and compact each of them.
///
/// This is everything both [`optimize`] and [`optimize_file`] do before they write anything.
fn load_and_compact(
    rrd_in: impl std::io::Read,
    options: &CompactionOptions,
) -> anyhow::Result<HashMap<StoreId, EntityDb>> {
    let entity_dbs = read_entity_dbs(rrd_in, &options.config)?;
    compact_entity_dbs(&entity_dbs, options)?;
    Ok(entity_dbs)
}

/// Rewrite every recursive `Clear` of an `.rrd` file as flat ones, and write the result to
/// `path_to_output_rrd`.
///
/// Each recursive `Clear` becomes a flat `Clear` on its entity, and every descendant of that
/// entity that has data gets a flat `Clear` with the same `RowId` and the same index values.
/// A reserved namespace, such as `/__properties`, only gets the `Clear`s from inside it.
///
/// The input must end with an RRD footer, which every file written by `rerun rrd migrate` has:
/// the entities of each recording are taken from it, so the file is read only once.
/// Memory grows with the number of entities and of `Clear` rows, not with the size of the file.
///
/// Every message is written back in the order it was read, and the chunks added to the
/// descendants follow the chunk they were copied from.
/// The output is stamped with the version of this build.
///
/// The output is written to a temporary file next to it, which replaces it only once the
/// rewrite succeeded, so the output may be the input.
///
/// Returns `None`, and writes nothing, if no recording of the input has a `Clear` at all.
///
/// Latest-at queries return the same rows before and after, except for the descendants of the
/// rows counted by [`RecursiveClearExpansion::num_recursive_rows_with_later_flat_clear`], and
/// for the reserved namespaces under a recursive `Clear` on `/`, which stop being cleared.
pub fn expand_recursive_clears_file(
    path_to_input_rrd: impl AsRef<Path>,
    path_to_output_rrd: impl AsRef<Path>,
) -> anyhow::Result<Option<RecursiveClearExpansion>> {
    re_tracing::profile_function!();

    let path_to_input_rrd = path_to_input_rrd.as_ref();
    let path_to_output_rrd = path_to_output_rrd.as_ref();

    let mut rrd_in = std::fs::File::open(path_to_input_rrd)
        .with_context(|| format!("couldn't open file. File path: {path_to_input_rrd:?}"))?;

    let footer = pollster::block_on(re_log_encoding::read_rrd_footer(&rrd_in))
        .with_context(|| format!("couldn't read RRD footer. File path: {path_to_input_rrd:?}"))?
        .with_context(|| {
            format!(
                "no RRD footer, run `rerun rrd migrate` on the file first. File path: {path_to_input_rrd:?}"
            )
        })?;

    let expanders = recursive_clear_expanders(&footer)?;
    if expanders.is_empty() {
        return Ok(None);
    }

    // Positional reads move the file cursor on Windows.
    rrd_in
        .rewind()
        .with_context(|| format!("couldn't rewind file. File path: {path_to_input_rrd:?}"))?;

    let output_dir = path_to_output_rrd
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut rrd_out = tempfile::NamedTempFile::new_in(output_dir)
        .with_context(|| format!("couldn't create temporary file. Directory: {output_dir:?}"))?;
    // The temporary file is only readable by its owner.
    rrd_in
        .metadata()
        .and_then(|metadata| rrd_out.as_file().set_permissions(metadata.permissions()))
        .with_context(|| format!("couldn't copy permissions. File path: {path_to_input_rrd:?}"))?;

    let expansion =
        expand_recursive_clears_stream(expanders, rrd_in, std::io::BufWriter::new(&mut rrd_out))
            .with_context(|| format!("couldn't rewrite file. File path: {path_to_input_rrd:?}"))?;

    rrd_out
        .persist(path_to_output_rrd)
        .with_context(|| format!("couldn't write file. File path: {path_to_output_rrd:?}"))?;

    Ok(Some(expansion))
}

/// One expander per recording of `footer` that has a `Clear` column.
///
/// An entity has data if one of its chunks has rows.
fn recursive_clear_expanders(
    footer: &re_log_encoding::RrdFooter,
) -> anyhow::Result<HashMap<StoreId, RecursiveClearExpander>> {
    let clear_component = archetypes::Clear::descriptor_is_recursive().component;

    footer
        .manifests
        .iter()
        .filter(|(store_id, manifest)| {
            store_id.kind() == StoreKind::Recording
                && manifest.sorbet_schema.fields().iter().any(|field| {
                    field
                        .metadata()
                        .get(re_types_core::FIELD_METADATA_KEY_COMPONENT)
                        .is_some_and(|component| component.as_str() == clear_component.as_str())
                })
        })
        .map(|(store_id, manifest)| {
            let entities_with_data = itertools::izip!(
                manifest.col_chunk_entity_path_iter()?,
                manifest.col_chunk_num_rows_iter()?
            )
            .filter(|(_entity_path, num_rows)| 0 < *num_rows)
            .map(|(entity_path, _num_rows)| entity_path);

            Ok((
                store_id.clone(),
                RecursiveClearExpander::new(entities_with_data),
            ))
        })
        .collect()
}

/// Decode `rrd_in` and re-encode it into `rrd_out` one message at a time, with the chunks of
/// every recording in `expanders` rewritten.
fn expand_recursive_clears_stream(
    mut expanders: HashMap<StoreId, RecursiveClearExpander>,
    rrd_in: impl std::io::Read,
    rrd_out: impl std::io::Write,
) -> anyhow::Result<RecursiveClearExpansion> {
    let decoder = re_log_encoding::DecoderApp::decode_eager(std::io::BufReader::new(rrd_in))
        .context("couldn't decode input")?;

    let mut encoder = re_log_encoding::Encoder::new_eager(
        re_build_info::CrateVersion::LOCAL,
        re_log_encoding::rrd::EncodingOptions::PROTOBUF_COMPRESSED,
        rrd_out,
    )
    .context("couldn't encode output")?;

    for msg in decoder {
        let msg = msg.context("couldn't decode message")?;

        let expanded = if let LogMsg::ArrowMsg(store_id, arrow_msg) = &msg
            && let Some(expander) = expanders.get_mut(store_id)
        {
            let chunk = Chunk::from_arrow_msg(arrow_msg).context("couldn't decode chunk")?;
            expander
                .expand(&chunk)
                .context("couldn't rewrite chunk")?
                .map(|chunks| (store_id, chunks))
        } else {
            None
        };

        if let Some((store_id, chunks)) = expanded {
            for chunk in chunks {
                encoder
                    .append(&LogMsg::ArrowMsg(
                        store_id.clone(),
                        chunk.to_arrow_msg().context("couldn't encode chunk")?,
                    ))
                    .context("couldn't encode message")?;
            }
        } else {
            encoder.append(&msg).context("couldn't encode message")?;
        }
    }

    encoder.finish().context("couldn't encode output")?;
    encoder
        .into_inner()
        .context("couldn't encode output")?
        .flush()
        .context("couldn't flush output")?;

    let mut total = RecursiveClearExpansion::default();
    for expander in expanders.into_values() {
        total += expander.finish();
    }

    Ok(total)
}

/// Decode a single `.rrd`/`.rbl` stream into one [`EntityDb`] per store it contains.
fn read_entity_dbs(
    rrd_in: impl std::io::Read,
    store_config: &ChunkStoreConfig,
) -> anyhow::Result<HashMap<StoreId, EntityDb>> {
    let decoder = re_log_encoding::DecoderApp::decode_eager(std::io::BufReader::new(rrd_in))
        .context("couldn't decode input")?;

    let mut entity_dbs: HashMap<StoreId, EntityDb> = Default::default();

    for msg in decoder {
        let msg = msg.context("couldn't decode message")?;
        let db = entity_dbs.entry(msg.store_id().clone()).or_insert_with(|| {
            let enable_viewer_indexes = false; // that would just slow us down for no reason
            EntityDb::with_store_config(
                msg.store_id().clone(),
                enable_viewer_indexes,
                store_config.clone(),
            )
        });
        db.add_log_msg(&msg).context("couldn't index chunk")?;
    }

    Ok(entity_dbs)
}

/// Compact every store in `entity_dbs`, in place.
///
/// The caller must be the sole owner of these stores: this reaches past the storage engine's lock
/// to swap the compacted store in, which is only sound while nothing else can observe them.
pub(crate) fn compact_entity_dbs(
    entity_dbs: &HashMap<StoreId, EntityDb>,
    options: &CompactionOptions,
) -> anyhow::Result<()> {
    let now = std::time::Instant::now();

    let num_physical_chunks = || {
        entity_dbs
            .values()
            .map(|db| db.storage_engine().store().num_physical_chunks() as u64)
            .sum::<u64>()
    };

    let num_chunks_before = num_physical_chunks();

    for db in entity_dbs.values() {
        // Safety: we are the only owners of that data, it's fine.
        #[expect(unsafe_code)]
        let engine = unsafe { db.storage_engine_raw() };

        let compacted = engine.read().store().compacted(options)?;
        *engine.write().store() = compacted;
    }

    let num_chunks_after = num_physical_chunks();

    let num_chunks_reduction = format!(
        "-{:3.3}%",
        100.0 - num_chunks_after as f64 / (num_chunks_before as f64 + f64::EPSILON) * 100.0
    );

    re_log::info!(
        num_chunks_before, num_chunks_after, num_chunks_reduction, time=?now.elapsed(),
        "compaction completed",
    );

    Ok(())
}

/// What [`optimize`] wrote.
#[derive(Clone, Copy, Debug)]
pub struct EncodeStats {
    /// Number of chunks in the output, blueprint chunks excluded.
    pub num_chunks: u64,

    /// Number of encoded message bytes written.
    ///
    /// This counts the messages only: the stream header and the footer (which holds the RRD
    /// manifest) are written around them, so the output is larger than this.
    pub num_bytes: u64,
}

/// Which version to stamp on a stream holding all of `entity_dbs`.
///
/// A single stream carries a single version, so we take the newest one we saw: a reader that can
/// handle it can handle the older stores too. Stores that never declared a version are ignored,
/// and if none of them did, we claim to be the version that wrote the file.
fn output_version(entity_dbs: &HashMap<StoreId, EntityDb>) -> re_build_info::CrateVersion<'static> {
    newest_version(
        entity_dbs
            .values()
            .filter_map(|db| db.store_info()?.store_version),
    )
}

/// The newest of `versions`, or the version of this build if there are none.
fn newest_version(
    versions: impl Iterator<Item = re_build_info::CrateVersion<'static>>,
) -> re_build_info::CrateVersion<'static> {
    versions.max().unwrap_or(re_build_info::CrateVersion::LOCAL)
}

/// Encode every store in `entity_dbs` into a single RRD stream.
pub(crate) fn encode_entity_dbs(
    entity_dbs: &HashMap<StoreId, EntityDb>,
    rrd_out: &mut impl std::io::Write,
) -> anyhow::Result<EncodeStats> {
    re_log::info!("preparing output…");
    let messages_rbl = entity_dbs
        .values()
        .filter(|entity_db| entity_db.store_kind() == StoreKind::Blueprint)
        .flat_map(|entity_db| entity_db.to_messages(None /* time selection */));

    let mut num_chunks = 0u64;
    let messages_rrd = entity_dbs
        .values()
        .filter(|entity_db| entity_db.store_kind() == StoreKind::Recording)
        .flat_map(|entity_db| entity_db.to_messages(None /* time selection */))
        .inspect(|msg| {
            num_chunks += matches!(msg, Ok(re_log_msg::LogMsg::ArrowMsg(_, _))) as u64;
        });

    // TODO(cmc): encoding options should match the original.
    let encoding_options = re_log_encoding::rrd::EncodingOptions::PROTOBUF_COMPRESSED;
    let version = output_version(entity_dbs);

    re_log::info!("encoding…");
    let num_bytes = re_log_encoding::Encoder::encode_into(
        version,
        encoding_options,
        // NOTE: We want to make sure all blueprints come first, so that the viewer can immediately
        // set up the viewport correctly.
        std::iter::chain(messages_rbl, messages_rrd),
        rrd_out,
    )
    .context("couldn't encode messages")?;

    Ok(EncodeStats {
        num_chunks,
        num_bytes,
    })
}

#[cfg(test)]
mod tests {
    use re_build_info::CrateVersion;
    use re_chunk::{ChunkResult, ComponentIdentifier, LatestAtQuery, RowId, TimelineName};
    use re_log_msg::{BlueprintActivationCommand, SetStoreInfo, StoreInfo, StoreSource};
    use re_log_types::example_components::{MyPoint, MyPoints};
    use re_log_types::{EntityPath, TimePoint, Timeline};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use super::*;

    /// Encode `messages` into a single RRD stream, with a footer.
    fn encode_messages(
        messages: Vec<LogMsg>,
        rrd_out: &mut impl std::io::Write,
    ) -> anyhow::Result<()> {
        re_log_encoding::Encoder::encode_into(
            CrateVersion::LOCAL,
            re_log_encoding::rrd::EncodingOptions::PROTOBUF_COMPRESSED,
            messages.into_iter().map(ChunkResult::Ok),
            rrd_out,
        )?;

        Ok(())
    }

    /// Writes `input` to a file, rewrites its recursive `Clear`s in place, and returns what the
    /// file holds then.
    fn expand_recursive_clears(input: &[u8]) -> anyhow::Result<(Vec<u8>, RecursiveClearExpansion)> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("recording.rrd");
        std::fs::write(&path, input)?;
        let permissions = std::fs::metadata(&path)?.permissions();

        let expansion =
            expand_recursive_clears_file(&path, &path)?.context("the input holds a `Clear`")?;

        assert_eq!(
            std::fs::read_dir(dir.path())?.count(),
            1,
            "no temporary file is left behind"
        );
        assert_eq!(
            std::fs::metadata(&path)?.permissions(),
            permissions,
            "the permissions are kept"
        );

        Ok((std::fs::read(&path)?, expansion))
    }

    /// A file without a `Clear` is left alone, and no output is written.
    #[test]
    fn expand_recursive_clears_skips_a_file_without_clears() -> anyhow::Result<()> {
        let input = encode_stores(&[(
            StoreId::random(StoreKind::Recording, "rerun_example_expand"),
            vec![
                points_chunk("/a", frame(1))?,
                points_chunk("/a/b", frame(1))?,
            ],
        )])?;

        let dir = tempfile::tempdir()?;
        let input_path = dir.path().join("input.rrd");
        let output_path = dir.path().join("output.rrd");
        std::fs::write(&input_path, input)?;

        assert_eq!(
            expand_recursive_clears_file(&input_path, &output_path)?,
            None
        );
        assert!(!output_path.exists());

        Ok(())
    }

    /// The entities come from the footer, so a file without one is refused.
    #[test]
    fn expand_recursive_clears_needs_a_footer() -> anyhow::Result<()> {
        let store_id = StoreId::random(StoreKind::Recording, "rerun_example_expand");
        let mut encoder = re_log_encoding::Encoder::local()?;
        encoder.do_not_emit_footer();
        encoder.append(&LogMsg::ArrowMsg(
            store_id,
            clear_chunk("/a", frame(1), &archetypes::Clear::new(true))?.to_arrow_msg()?,
        ))?;
        encoder.finish()?;

        let dir = tempfile::tempdir()?;
        let input_path = dir.path().join("input.rrd");
        std::fs::write(&input_path, encoder.into_inner()?)?;

        let err = expand_recursive_clears_file(&input_path, dir.path().join("output.rrd"))
            .expect_err("a file without a footer has no list of entities");
        assert!(format!("{err:#}").contains("no RRD footer"), "{err:#}");

        Ok(())
    }

    /// An empty recording whose store info carries `store_version`.
    fn versioned_entity_db(
        recording_id: &str,
        store_version: Option<CrateVersion<'static>>,
    ) -> anyhow::Result<(StoreId, EntityDb)> {
        let store_id = StoreId::recording("rerun_example_optimize", recording_id);
        let mut db = EntityDb::new(store_id.clone());
        db.add_log_msg(&LogMsg::SetStoreInfo(SetStoreInfo {
            row_id: *RowId::ZERO,
            info: StoreInfo {
                store_id: store_id.clone(),
                store_source: StoreSource::Unknown,
                store_version,
            },
        }))?;
        Ok((store_id, db))
    }

    /// Merging recordings of different vintages should stamp the output with the newest of them,
    /// no matter which store we happen to walk first, and no matter which ones carry a version.
    #[test]
    fn output_version_is_the_newest_of_all_stores() -> anyhow::Result<()> {
        let newest = CrateVersion::new(0, 42, 0);

        let mut entity_dbs = HashMap::new();
        for (recording_id, version) in [
            ("a_unversioned", None),
            ("b_newest", Some(newest)),
            ("c_older", Some(CrateVersion::new(0, 41, 0))),
        ] {
            let (store_id, db) = versioned_entity_db(recording_id, version)?;
            entity_dbs.insert(store_id, db);
        }

        assert_eq!(newest, output_version(&entity_dbs));

        Ok(())
    }

    /// Writes one single-row chunk per frame: maximally fragmented input for [`optimize`].
    fn write_fragmented_rrd(path: &Path, num_chunks: usize) -> anyhow::Result<()> {
        let store_id = StoreId::random(StoreKind::Recording, "rerun_example_optimize");
        let entity_path = EntityPath::from("/sensor");
        let timeline = Timeline::new_sequence("frame");

        let mut msgs: Vec<ChunkResult<LogMsg>> = vec![Ok(LogMsg::SetStoreInfo(SetStoreInfo {
            row_id: *RowId::ZERO,
            info: StoreInfo::new(store_id.clone(), StoreSource::Unknown),
        }))];

        for i in 0..num_chunks {
            let frame = i64::try_from(i)?;
            let point = MyPoint::new(i as f32, i as f32);
            let chunk = Chunk::builder(entity_path.clone())
                .with_component_batch(
                    RowId::new(),
                    TimePoint::from_iter([(timeline, frame)]),
                    (MyPoints::descriptor_points(), &[point]),
                )
                .build()?;
            msgs.push(Ok(LogMsg::ArrowMsg(
                store_id.clone(),
                chunk.to_arrow_msg()?,
            )));
        }

        let mut rrd_out = std::io::BufWriter::new(std::fs::File::create(path)?);
        re_log_encoding::Encoder::encode_into(
            re_build_info::CrateVersion::LOCAL,
            re_log_encoding::rrd::EncodingOptions::PROTOBUF_COMPRESSED,
            msgs,
            &mut rrd_out,
        )?;
        rrd_out.flush()?;

        Ok(())
    }

    /// Number of chunks and total number of rows in an RRD file.
    fn chunk_stats(path: &Path) -> anyhow::Result<(usize, u64)> {
        chunk_stats_of(std::fs::File::open(path)?)
    }

    /// Number of chunks and total number of rows in an RRD stream.
    fn chunk_stats_of(rrd: impl std::io::Read) -> anyhow::Result<(usize, u64)> {
        let mut num_chunks = 0;
        let mut num_rows = 0;
        for msg in re_log_encoding::DecoderApp::decode_eager(std::io::BufReader::new(rrd))? {
            if let LogMsg::ArrowMsg(_, arrow_msg) = msg? {
                num_chunks += 1;
                num_rows += Chunk::from_arrow_msg(&arrow_msg)?.num_rows() as u64;
            }
        }

        Ok((num_chunks, num_rows))
    }

    /// The reader/writer API should work without ever touching the filesystem.
    #[test]
    fn optimize_works_in_memory() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path_to_input_rrd = dir.path().join("input.rrd");
        write_fragmented_rrd(&path_to_input_rrd, 100)?;
        let input = std::fs::read(&path_to_input_rrd)?;

        let mut output: Vec<u8> = Vec::new();
        let stats = optimize(
            std::io::Cursor::new(&input),
            &mut output,
            &OptimizationProfile::OBJECT_STORE,
        )?;

        let (num_chunks_before, num_rows_before) = chunk_stats_of(input.as_slice())?;
        let (num_chunks_after, num_rows_after) = chunk_stats_of(output.as_slice())?;

        assert_eq!(100, num_chunks_before);
        assert_eq!(num_chunks_after as u64, stats.num_chunks);
        assert!(0 < stats.num_bytes && stats.num_bytes < output.len() as u64);
        assert!(num_chunks_after < num_chunks_before);
        assert_eq!(num_rows_before, num_rows_after);

        Ok(())
    }

    /// [`optimize_file`] reads its input in full before it creates its output, so the two are
    /// allowed to be the very same file — just like `rerun rrd optimize -o out.rrd out.rrd`.
    #[test]
    fn optimize_file_can_work_in_place() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path_to_rrd = dir.path().join("in_place.rrd");

        write_fragmented_rrd(&path_to_rrd, 100)?;
        let (num_chunks_before, num_rows_before) = chunk_stats(&path_to_rrd)?;

        optimize_file(
            &path_to_rrd,
            &path_to_rrd,
            &OptimizationProfile::OBJECT_STORE,
        )?;

        let (num_chunks_after, num_rows_after) = chunk_stats(&path_to_rrd)?;

        assert!(num_chunks_after < num_chunks_before);
        assert_eq!(num_rows_before, num_rows_after);

        Ok(())
    }

    /// A failed read should not leave an output file behind: it is created only after the input has
    /// been read in full.
    #[test]
    fn optimize_file_leaves_no_output_behind_on_a_failed_read() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path_to_input_rrd = dir.path().join("garbage.rrd");
        let path_to_output_rrd = dir.path().join("output.rrd");

        std::fs::write(&path_to_input_rrd, b"this is not an rrd file")?;

        optimize_file(
            &path_to_input_rrd,
            &path_to_output_rrd,
            &OptimizationProfile::OBJECT_STORE,
        )
        .expect_err("garbage input should be an error");

        assert!(!path_to_output_rrd.exists(), "an output file was created");

        Ok(())
    }

    /// A bad output path surfaces as the create error, once the input has been read.
    #[test]
    fn optimize_file_rejects_a_bad_output_path() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path_to_input_rrd = dir.path().join("input.rrd");
        write_fragmented_rrd(&path_to_input_rrd, 1)?;

        let err = optimize_file(
            &path_to_input_rrd,
            dir.path().join("nonexistent").join("output.rrd"),
            &OptimizationProfile::OBJECT_STORE,
        )
        .expect_err("a missing output directory should be an error");

        assert!(
            format!("{err:#}").contains("couldn't create file"),
            "unexpected error: {err:#}"
        );

        Ok(())
    }

    #[test]
    fn optimize_file_compacts_and_preserves_rows() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path_to_input_rrd = dir.path().join("input.rrd");
        let path_to_output_rrd = dir.path().join("output.rrd");

        write_fragmented_rrd(&path_to_input_rrd, 100)?;

        let stats = optimize_file(
            &path_to_input_rrd,
            &path_to_output_rrd,
            &OptimizationProfile::OBJECT_STORE,
        )?;

        let (num_chunks_before, num_rows_before) = chunk_stats(&path_to_input_rrd)?;
        let (num_chunks_after, num_rows_after) = chunk_stats(&path_to_output_rrd)?;

        assert_eq!(100, num_chunks_before);
        assert_eq!(num_chunks_after as u64, stats.num_chunks);
        assert!(
            num_chunks_after < num_chunks_before,
            "expected fewer chunks after optimization, got {num_chunks_after} vs {num_chunks_before}"
        );
        assert_eq!(num_rows_before, num_rows_after);

        Ok(())
    }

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

    fn clear_chunk(
        entity_path: &str,
        timepoint: TimePoint,
        clear: &archetypes::Clear,
    ) -> anyhow::Result<Chunk> {
        Ok(Chunk::builder(entity_path)
            .with_archetype(RowId::new(), timepoint, clear)
            .build()?)
    }

    /// The chunks of a recording that has recursive clears on a timeline and static ones.
    ///
    /// `/a` also gets a flat clear at the frame of its recursive clear, logged before it.
    fn chunks_with_recursive_clears() -> anyhow::Result<Vec<Chunk>> {
        let flat = archetypes::Clear::flat();
        let recursive = archetypes::Clear::new(true);

        Ok(vec![
            points_chunk("/a", frame(1))?,
            points_chunk("/a/b", frame(1))?,
            points_chunk("/a/b/c", frame(1))?,
            points_chunk("/a/e/f", TimePoint::STATIC)?,
            points_chunk("/x", frame(1))?,
            clear_chunk("/a", frame(2), &flat)?,
            clear_chunk("/a", frame(2), &recursive)?,
            points_chunk("/a", frame(3))?,
            points_chunk("/a/b", frame(3))?,
            points_chunk("/a/b/c", frame(4))?,
            points_chunk("/s/t", frame(1))?,
            points_chunk("/s/t", TimePoint::STATIC)?,
            clear_chunk("/s", TimePoint::STATIC, &recursive)?,
            points_chunk("/s/u", TimePoint::STATIC)?,
            points_chunk("/s/v", frame(5))?,
        ])
    }

    /// Encodes one store per `(store id, chunks)` into a single RRD stream.
    fn encode_stores(stores: &[(StoreId, Vec<Chunk>)]) -> anyhow::Result<Vec<u8>> {
        let mut msgs: Vec<ChunkResult<LogMsg>> = Vec::new();
        for (store_id, chunks) in stores {
            msgs.push(Ok(LogMsg::SetStoreInfo(SetStoreInfo {
                row_id: *RowId::ZERO,
                info: StoreInfo::new(store_id.clone(), StoreSource::Unknown),
            })));
            for chunk in chunks {
                msgs.push(Ok(LogMsg::ArrowMsg(
                    store_id.clone(),
                    chunk.to_arrow_msg()?,
                )));
            }
        }

        let mut rrd = Vec::new();
        re_log_encoding::Encoder::encode_into(
            re_build_info::CrateVersion::LOCAL,
            re_log_encoding::rrd::EncodingOptions::PROTOBUF_COMPRESSED,
            msgs,
            &mut rrd,
        )?;

        Ok(rrd)
    }

    /// The chunks of each store in an RRD stream.
    fn decode_stores(rrd: &[u8]) -> anyhow::Result<HashMap<StoreId, Vec<Arc<Chunk>>>> {
        let mut stores: HashMap<StoreId, Vec<Arc<Chunk>>> = HashMap::new();
        for msg in re_log_encoding::DecoderApp::decode_eager(std::io::BufReader::new(rrd))? {
            if let LogMsg::ArrowMsg(store_id, arrow_msg) = msg? {
                stores
                    .entry(store_id)
                    .or_default()
                    .push(Arc::new(Chunk::from_arrow_msg(&arrow_msg)?));
            }
        }

        Ok(stores)
    }

    type LatestAtRows = BTreeMap<(EntityPath, ComponentIdentifier, i64), Option<RowId>>;

    /// The row that a latest-at query returns for every component of every entity at every
    /// frame of `chunks`, `Clear`s left out.
    fn latest_at_rows(chunks: &[Arc<Chunk>]) -> anyhow::Result<LatestAtRows> {
        let timeline = TimelineName::from_static_str("frame");
        let clear_component = archetypes::Clear::descriptor_is_recursive().component;

        let mut db = EntityDb::new(StoreId::random(
            StoreKind::Recording,
            "rerun_example_expand_recursive_clears",
        ));
        for chunk in chunks {
            db.add_chunk(chunk)?;
        }

        let columns: BTreeSet<(EntityPath, ComponentIdentifier)> = chunks
            .iter()
            .flat_map(|chunk| {
                chunk
                    .components()
                    .keys()
                    .map(|component| (chunk.entity_path().clone(), *component))
            })
            .filter(|(_entity_path, component)| *component != clear_component)
            .collect();
        let frames: BTreeSet<i64> = chunks
            .iter()
            .filter_map(|chunk| chunk.timelines().get(&timeline))
            .flat_map(|time_column| time_column.times_raw().iter().copied())
            .collect();

        let mut rows = LatestAtRows::new();
        for (entity_path, component) in &columns {
            for frame in &frames {
                let row_id = db
                    .latest_at(
                        &LatestAtQuery::new(timeline, *frame),
                        entity_path,
                        [*component],
                    )
                    .components
                    .get(component)
                    .and_then(|unit| unit.row_id());
                rows.insert((entity_path.clone(), *component, *frame), row_id);
            }
        }

        Ok(rows)
    }

    /// After the rewrite no recursive `Clear` is left, and latest-at queries return the same
    /// rows as before.
    #[test]
    fn expand_recursive_clears_keeps_what_latest_at_returns() -> anyhow::Result<()> {
        let recording_id = StoreId::random(StoreKind::Recording, "rerun_example_expand");
        let input = encode_stores(&[(recording_id.clone(), chunks_with_recursive_clears()?)])?;

        let (output, expansion) = expand_recursive_clears(&input)?;

        assert_eq!(
            expansion,
            RecursiveClearExpansion {
                num_recursive_rows: 2,
                num_added_rows: 6,
                num_entities_with_added_rows: 6,
                num_recursive_rows_with_later_flat_clear: 0,
            }
        );

        let original = decode_stores(&input)?;
        let expanded = decode_stores(&output)?;

        assert!(
            !expanded[&recording_id]
                .iter()
                .any(|chunk| chunk.recursive_clear_rows().is_some())
        );

        let rows_before = latest_at_rows(&original[&recording_id])?;
        let rows_after = latest_at_rows(&expanded[&recording_id])?;
        assert_eq!(rows_before, rows_after);

        let points = MyPoints::descriptor_points().component;
        for (entity_path, frame) in [("/a/b/c", 2), ("/a/b/c", 3), ("/s/t", 5)] {
            assert_eq!(
                rows_before.get(&(entity_path.into(), points, frame)),
                Some(&None),
                "{entity_path} should be cleared at frame {frame}"
            );
        }

        Ok(())
    }

    /// What a message is, for comparing the messages of two streams: chunks by their id.
    fn message_summaries(rrd: &[u8]) -> anyhow::Result<Vec<(StoreId, String)>> {
        re_log_encoding::DecoderApp::decode_eager(std::io::BufReader::new(rrd))?
            .map(|msg| {
                Ok(match msg? {
                    LogMsg::SetStoreInfo(msg) => (msg.info.store_id, "store info".to_owned()),
                    LogMsg::ArrowMsg(store_id, arrow_msg) => {
                        let chunk = Chunk::from_arrow_msg(&arrow_msg)?;
                        (store_id, chunk.id().to_string())
                    }
                    LogMsg::BlueprintActivationCommand(cmd) => {
                        (cmd.blueprint_id.clone(), format!("{cmd:?}"))
                    }
                })
            })
            .collect()
    }

    /// Every message comes out as it went in, in the same order, except the chunk with the
    /// recursive `Clear`: it is replaced by its flat version and the chunk added to `/a/b`.
    /// Blueprints are never rewritten.
    #[test]
    fn expand_recursive_clears_writes_everything_else_back_as_read() -> anyhow::Result<()> {
        let rewritten_id = StoreId::random(StoreKind::Recording, "rerun_example_expand");
        let untouched_id = StoreId::random(StoreKind::Recording, "rerun_example_expand");
        let blueprint_id = StoreId::random(StoreKind::Blueprint, "rerun_example_expand");

        let store_info = |store_id: &StoreId| {
            LogMsg::SetStoreInfo(SetStoreInfo {
                row_id: *RowId::ZERO,
                info: StoreInfo::new(store_id.clone(), StoreSource::Unknown),
            })
        };
        let chunk_msg = |store_id: &StoreId, chunk: Chunk| -> anyhow::Result<LogMsg> {
            Ok(LogMsg::ArrowMsg(store_id.clone(), chunk.to_arrow_msg()?))
        };
        let recursive = archetypes::Clear::new(true);

        let mut input: Vec<u8> = Vec::new();
        encode_messages(
            vec![
                store_info(&untouched_id),
                store_info(&blueprint_id),
                chunk_msg(&blueprint_id, points_chunk("/view/child", frame(1))?)?,
                chunk_msg(&untouched_id, points_chunk("/b", frame(2))?)?,
                store_info(&rewritten_id),
                chunk_msg(&rewritten_id, points_chunk("/a/b", frame(1))?)?,
                chunk_msg(&blueprint_id, clear_chunk("/view", frame(2), &recursive)?)?,
                LogMsg::BlueprintActivationCommand(BlueprintActivationCommand {
                    blueprint_id: blueprint_id.clone(),
                    make_active: false,
                    make_default: true,
                }),
                chunk_msg(&rewritten_id, clear_chunk("/a", frame(2), &recursive)?)?,
                chunk_msg(&untouched_id, points_chunk("/b", frame(1))?)?,
            ],
            &mut input,
        )?;

        let (output, expansion) = expand_recursive_clears(&input)?;
        assert_eq!(expansion.num_recursive_rows, 1);

        let input_summaries = message_summaries(&input)?;
        let input_chunks: BTreeSet<&String> = input_summaries.iter().map(|(_, s)| s).collect();
        let output_summaries: Vec<(StoreId, String)> = message_summaries(&output)?
            .into_iter()
            .map(|(store_id, summary)| {
                if input_chunks.contains(&summary) {
                    (store_id, summary)
                } else {
                    (store_id, "rewritten".to_owned())
                }
            })
            .collect();

        let mut expected = input_summaries.clone();
        expected.splice(
            8..9,
            [
                (rewritten_id.clone(), "rewritten".to_owned()),
                (rewritten_id.clone(), "rewritten".to_owned()),
            ],
        );
        assert_eq!(expected, output_summaries);

        Ok(())
    }

    /// Latest-at queries only look at the latest `Clear` of an ancestor, so a flat `Clear` after
    /// a recursive one brings the descendants' data back
    /// (<https://github.com/rerun-io/rerun/issues/7631>).
    /// After the rewrite that data stays cleared, and the row is counted.
    #[test]
    fn expand_recursive_clears_applies_a_recursive_clear_with_a_later_flat_clear()
    -> anyhow::Result<()> {
        let recording_id = StoreId::random(StoreKind::Recording, "rerun_example_expand");
        let input = encode_stores(&[(
            recording_id.clone(),
            vec![
                points_chunk("/a/b", frame(1))?,
                clear_chunk("/a", frame(2), &archetypes::Clear::new(true))?,
                clear_chunk("/a", frame(5), &archetypes::Clear::flat())?,
            ],
        )])?;

        let (output, expansion) = expand_recursive_clears(&input)?;
        assert_eq!(expansion.num_recursive_rows_with_later_flat_clear, 1);

        let points = MyPoints::descriptor_points().component;
        let rows_before = latest_at_rows(&decode_stores(&input)?[&recording_id])?;
        let rows_after = latest_at_rows(&decode_stores(&output)?[&recording_id])?;
        let row_at = |rows: &LatestAtRows, frame: i64| rows[&("/a/b".into(), points, frame)];

        assert!(row_at(&rows_before, 1).is_some());
        assert_eq!(row_at(&rows_before, 2), None);
        assert_eq!(row_at(&rows_before, 5), row_at(&rows_before, 1));

        assert_eq!(row_at(&rows_after, 1), row_at(&rows_before, 1));
        assert_eq!(row_at(&rows_after, 2), None);
        assert_eq!(row_at(&rows_after, 5), None);

        Ok(())
    }

    /// A descendant whose chunks have no rows has no data, and gets no clear.
    #[test]
    fn expand_recursive_clears_skips_descendants_without_rows() -> anyhow::Result<()> {
        let input = encode_stores(&[(
            StoreId::random(StoreKind::Recording, "rerun_example_expand"),
            vec![
                points_chunk("/a/b", frame(1))?,
                Chunk::builder("/a/c").build()?,
                clear_chunk("/a", frame(2), &archetypes::Clear::new(true))?,
            ],
        )])?;

        let (_output, expansion) = expand_recursive_clears(&input)?;

        assert_eq!(expansion.num_added_rows, 1);
        assert_eq!(expansion.num_entities_with_added_rows, 1);

        Ok(())
    }

    /// A second run finds nothing left to rewrite, and adds nothing.
    #[test]
    fn expand_recursive_clears_twice_changes_nothing() -> anyhow::Result<()> {
        let input = encode_stores(&[(
            StoreId::random(StoreKind::Recording, "rerun_example_expand"),
            chunks_with_recursive_clears()?,
        )])?;

        let (once, _expansion) = expand_recursive_clears(&input)?;
        let (twice, expansion) = expand_recursive_clears(&once)?;

        assert_eq!(expansion, RecursiveClearExpansion::default());
        assert_eq!(
            chunk_stats_of(once.as_slice())?,
            chunk_stats_of(twice.as_slice())?
        );

        Ok(())
    }
}
