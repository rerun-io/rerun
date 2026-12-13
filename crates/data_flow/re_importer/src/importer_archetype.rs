use re_chunk::{Chunk, RowId};
use re_log_types::{ApplicationId, EntityPath, TimePoint};

use crate::{ImportedData, Importer, ImporterError, importer_ply::load_ply};

// ---

/// Imports data from any supported file or in-memory contents as native [`re_sdk_types::Archetype`]s.
///
/// This is a simple generic [`Importer`] for filetypes that match 1-to-1 with our builtin
/// archetypes.
pub struct ArchetypeImporter;

impl Importer for ArchetypeImporter {
    #[inline]
    fn name(&self) -> String {
        "rerun.importers.Archetype".into()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn import_from_path(
        &self,
        settings: &crate::ImporterSettings,
        filepath: std::path::PathBuf,
        tx: crossbeam::channel::Sender<ImportedData>,
    ) -> Result<(), crate::ImporterError> {
        use anyhow::Context as _;

        // NOTE: We're not just checking whether this is or isn't any kind of file here: we
        // are specifically checking whether this is a vanilla, run-of-the-mill, boring file.
        // Not a socket, not a fifo, not some obscure named pipe, and certainly not a symlink to
        // any of these things: just a basic file. Anything other than a vanilla file is assumed to
        // be an RRD stream by default, and therefore will be handled by the RRD importer.
        //
        // This is super important because, if that thing does turn out to be a fifo or something of
        // that nature (e.g. `rerun <(curl …)`), and we end up reading from it, then the RRD importer
        // will end up executing on top of a racy, partial RRD stream (because these virtual streams
        // have process-global state). The end result will be what looks like a bunch of corrupt data and
        // the decoder which will start spewing random confusing errors.
        if !filepath.is_file() {
            return Err(crate::ImporterError::Incompatible(filepath.clone()));
        }

        re_tracing::profile_function!(filepath.display().to_string());

        let contents = {
            re_tracing::profile_scope!("fs::read");
            std::fs::read(&filepath).with_context(|| format!("Failed to read file {filepath:?}"))?
        };
        let contents = std::borrow::Cow::Owned(contents);

        self.import_from_file_contents(settings, filepath, contents, tx)
    }

    fn import_from_file_contents(
        &self,
        settings: &crate::ImporterSettings,
        filepath: std::path::PathBuf,
        contents: std::borrow::Cow<'_, [u8]>,
        tx: crossbeam::channel::Sender<ImportedData>,
    ) -> Result<(), crate::ImporterError> {
        re_tracing::profile_function!(filepath.display().to_string());

        let entity_path = settings
            .entity_path_prefix
            .clone()
            .map(|prefix| prefix / EntityPath::from_file_path(&filepath))
            .unwrap_or_else(|| EntityPath::from_file_path(&filepath));

        #[cfg_attr(target_arch = "wasm32", expect(unused_mut))]
        let mut timepoint = TimePoint::STATIC;

        #[cfg(not(target_arch = "wasm32"))]
        if false && let Ok(metadata) = filepath.metadata() {
            // TODO(cmc): log these once heuristics (I think?) are fixed
            use re_log_types::TimeCell;

            if let Some(created) = metadata
                .created()
                .ok()
                .and_then(|t| TimeCell::try_from(t).ok())
            {
                timepoint.insert_cell("created_at", created);
            }
            if let Some(modified) = metadata
                .modified()
                .ok()
                .and_then(|t| TimeCell::try_from(t).ok())
            {
                timepoint.insert_cell("modified_at", modified);
            }
            if let Some(accessed) = metadata
                .accessed()
                .ok()
                .and_then(|t| TimeCell::try_from(t).ok())
            {
                timepoint.insert_cell("accessed_at", accessed);
            }
        }

        let store_id = settings.opened_store_id.clone().unwrap_or_else(|| {
            re_log_types::StoreId::recording(
                settings
                    .application_id
                    .clone()
                    .unwrap_or_else(ApplicationId::random),
                settings.recording_id.clone(),
            )
        });

        type LoadResult = Result<Box<dyn Iterator<Item = Chunk>>, ImporterError>;
        type Loader = fn(&std::path::Path, TimePoint, EntityPath, Vec<u8>) -> LoadResult;
        type Candidate = (&'static [&'static str], &'static str, Loader);

        static CANDIDATES: &[Candidate] = &[
            (
                crate::SUPPORTED_AUDIO_EXTENSIONS,
                "Loading audio...",
                load_audio,
            ),
            (&["ply"], "Loading PLY...", load_ply),
            (
                crate::SUPPORTED_MESH_EXTENSIONS,
                "Loading 3D model...",
                load_mesh,
            ),
            (
                crate::SUPPORTED_TEXT_EXTENSIONS,
                "Loading text document...",
                load_text_document,
            ),
            #[cfg(feature = "video")]
            (
                crate::SUPPORTED_VIDEO_EXTENSIONS,
                "Loading video...",
                load_video,
            ),
            #[cfg(feature = "image")]
            (
                crate::SUPPORTED_IMAGE_EXTENSIONS,
                "Loading image...",
                load_image,
            ),
            #[cfg(feature = "image")]
            (
                crate::SUPPORTED_DEPTH_IMAGE_EXTENSIONS,
                "Loading depth image...",
                load_depth_image,
            ),
        ];

        let extension = crate::extension(&filepath);
        CANDIDATES
            .iter()
            .find_map(|(extensions, msg, loader)| {
                extensions.contains(&extension.as_str()).then(|| {
                    re_log::debug!(?filepath, importer = self.name(), msg);
                    loader(
                        &filepath,
                        timepoint.clone(),
                        entity_path.clone(),
                        contents.clone().into_owned(),
                    )
                })
            })
            .ok_or_else(|| crate::ImporterError::Incompatible(filepath.clone()))?
            .map(|chunks| {
                chunks
                    .into_iter()
                    .map_while(|chunk| {
                        re_quota_channel::send_crossbeam(
                            &tx,
                            ImportedData::Chunk {
                                importer_name: self.name(),
                                store_id: store_id.clone(),
                                chunk,
                            },
                        )
                        .ok()
                    })
                    .count()
            })
            .inspect(|&num_sent| {
                if num_sent == 0 {
                    re_log::warn!("{} is empty", filepath.display());
                }
            })
            .map(|_| ())
    }
}

// ---
#[cfg(feature = "image")]
fn load_image(
    filepath: &std::path::Path,
    timepoint: TimePoint,
    entity_path: EntityPath,
    contents: Vec<u8>,
) -> Result<Box<dyn Iterator<Item = Chunk>>, ImporterError> {
    re_tracing::profile_function!();

    let mut arch = re_sdk_types::archetypes::EncodedImage::from_file_contents(contents);

    if let Ok(format) = image::ImageFormat::from_path(filepath) {
        arch = arch.with_media_type(format.to_mime_type());
    }

    Chunk::builder(entity_path)
        .with_archetype(RowId::new(), timepoint, &arch)
        .build()
        .map_err(ImporterError::from)
        .map(std::iter::once)
        .map(|chunks| Box::new(chunks) as Box<dyn Iterator<Item = Chunk>>)
}

#[cfg(feature = "image")]
fn load_depth_image(
    filepath: &std::path::Path,
    timepoint: TimePoint,
    entity_path: EntityPath,
    contents: Vec<u8>,
) -> Result<Box<dyn Iterator<Item = Chunk>>, ImporterError> {
    re_tracing::profile_function!();

    let mut arch = re_sdk_types::archetypes::EncodedDepthImage::from_file_contents(contents);

    if let Ok(format) = image::ImageFormat::from_path(filepath) {
        arch = arch.with_media_type(format.to_mime_type());
    } else if filepath
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.to_lowercase() == "rvl")
    {
        arch = arch.with_media_type(re_sdk_types::components::MediaType::RVL);
    }

    Chunk::builder(entity_path)
        .with_archetype(RowId::new(), timepoint, &arch)
        .build()
        .map_err(ImporterError::from)
        .map(std::iter::once)
        .map(|chunks| Box::new(chunks) as Box<dyn Iterator<Item = Chunk>>)
}

#[cfg(feature = "video")]
fn load_video(
    filepath: &std::path::Path,
    mut timepoint: TimePoint,
    entity_path: EntityPath,
    contents: Vec<u8>,
) -> Result<Box<dyn Iterator<Item = Chunk>>, ImporterError> {
    re_tracing::profile_function!();

    let video_timeline = re_log_types::Timeline::new_duration("video");
    timepoint.insert_cell(
        *video_timeline.name(),
        re_log_types::TimeCell::ZERO_DURATION,
    );

    let config = re_mp4_reader::Mp4Config {
        mode: re_mp4_reader::Mode::Asset { timepoint },
        timeline_name: "video".into(),
        timeline_type: re_log_types::TimeType::DurationNs,
    };

    // An up-front failure (e.g. the asset being too large) aborts the import.
    let debug_name = filepath.display().to_string();
    let chunks = re_mp4_reader::load_mp4_from_bytes(contents, &config, entity_path, &debug_name)
        .map_err(|err| ImporterError::Mp4 {
            path: filepath.to_path_buf(),
            source: err,
        })?;

    // The returned iterator is lazy — chunks are constructed one at a time as
    // the caller drains it. A per-chunk failure is *not* fatal: we log it and
    // stop, keeping whatever chunks were produced before it (partial import).
    // (Unreadable frame timestamps are not an error at all — `re_mp4_reader`
    // handles that leniently by emitting only the asset chunk.)
    let filepath = filepath.to_path_buf();
    Ok(chunks.map_while(move |chunk| match chunk {
        Ok(chunk) => Some(chunk),
        Err(err) => {
            re_log::warn!(?filepath, "Failed to load chunk from video: {err}");
            None
        }
    }))
    .map(|chunks| Box::new(chunks) as Box<dyn Iterator<Item = Chunk>>)
}

/// The audio starts playing at the time it is logged, so it is placed at zero on
/// its own `audio` duration timeline, mirroring how `load_video` handles `.mp4` files.
fn load_audio(
    filepath: &std::path::Path,
    mut timepoint: TimePoint,
    entity_path: EntityPath,
    contents: Vec<u8>,
) -> Result<Box<dyn Iterator<Item = Chunk>>, ImporterError> {
    re_tracing::profile_function!();

    let audio_timeline = re_log_types::Timeline::new_duration("audio");
    timepoint.insert_cell(
        *audio_timeline.name(),
        re_log_types::TimeCell::ZERO_DURATION,
    );

    let arch = re_sdk_types::archetypes::AssetAudio::from_file_contents(
        contents,
        re_sdk_types::components::MediaType::guess_from_path(filepath),
    );
    Chunk::builder(entity_path)
        .with_archetype(RowId::new(), timepoint, &arch)
        .build()
        .map_err(ImporterError::from)
        .map(std::iter::once)
        .map(|chunks| Box::new(chunks) as Box<dyn Iterator<Item = Chunk>>)
}

fn load_mesh(
    filepath: &std::path::Path,
    timepoint: TimePoint,
    entity_path: EntityPath,
    contents: Vec<u8>,
) -> Result<Box<dyn Iterator<Item = Chunk>>, ImporterError> {
    re_tracing::profile_function!();

    let arch = re_sdk_types::archetypes::Asset3D::from_file_contents(
        contents,
        re_sdk_types::components::MediaType::guess_from_path(filepath),
    );
    Chunk::builder(entity_path)
        .with_archetype(RowId::new(), timepoint, &arch)
        .build()
        .map_err(ImporterError::from)
        .map(std::iter::once)
        .map(|chunks| Box::new(chunks) as Box<dyn Iterator<Item = Chunk>>)
}

fn load_text_document(
    filepath: &std::path::Path,
    timepoint: TimePoint,
    entity_path: EntityPath,
    contents: Vec<u8>,
) -> Result<Box<dyn Iterator<Item = Chunk>>, ImporterError> {
    re_tracing::profile_function!();

    let arch = re_sdk_types::archetypes::TextDocument::from_file_contents(
        contents,
        re_sdk_types::components::MediaType::guess_from_path(filepath),
    )
    .map_err(anyhow::Error::from)?;

    Chunk::builder(entity_path)
        .with_archetype(RowId::new(), timepoint, &arch)
        .build()
        .map_err(ImporterError::from)
        .map(std::iter::once)
        .map(|chunks| Box::new(chunks) as Box<dyn Iterator<Item = Chunk>>)
}
