use std::time::Duration;

use anyhow::Context as _;
use camino::Utf8PathBuf;
use indicatif::ProgressBar;
use itertools::Itertools as _;
use rayon::prelude::*;
use re_build_info::CrateVersion;
use re_error::try_eprintln;
use re_log_encoding::rrd::EncodingOptions;

use crate::rrd::RecursiveClearExpansion;

#[derive(Debug, Clone, clap::Parser)]
pub struct MigrateCommand {
    /// Paths to rrd files to migrate
    path_to_input_rrds: Vec<Utf8PathBuf>,

    /// Keep recursive `Clear`s as they are, instead of rewriting them as flat ones.
    ///
    /// Recursive clears are deprecated, so by default each one becomes a flat `Clear` on its
    /// entity, plus a flat `Clear` at the same time on every descendant of that entity that has
    /// data.
    /// Recording properties are left alone by a recursive `Clear` on `/`.
    ///
    /// What the Viewer shows stays the same, with one exception.
    /// A recursive `Clear` that has a later flat `Clear` on the same entity stopped applying to
    /// the descendants from that later `Clear` on (<https://github.com/rerun-io/rerun/issues/7631>).
    /// After the rewrite it keeps applying, and a warning is printed for each such file.
    ///
    /// Files that already have a `.backup.rrd` are not migrated again, but their recursive
    /// `Clear`s are still rewritten.
    #[clap(long)]
    keep_recursive_clears: bool,
}

impl MigrateCommand {
    pub fn run(&self) -> anyhow::Result<()> {
        let Self {
            mut path_to_input_rrds,
            keep_recursive_clears,
        } = self.clone();
        let expand_recursive_clears = !keep_recursive_clears;

        let num_files_before = path_to_input_rrds.len();

        path_to_input_rrds.retain(|f| !f.to_string().ends_with(".backup.rrd"));

        let num_files = path_to_input_rrds.len();

        if num_files < num_files_before {
            try_eprintln!(
                "Ignored {} file(s) that are called .backup.rrd, and are therefore assumed to already have been migrated",
                num_files_before - num_files
            )?;
        }

        // Sanity-check input:
        for path in &path_to_input_rrds {
            anyhow::ensure!(path.exists(), "No such file: {path}");
        }

        try_eprintln!("Migrating {num_files} .rrd file(s)…")?;

        let progress =
            ProgressBar::new(path_to_input_rrds.len() as u64).with_message("Migrating rrd:s");
        progress.enable_steady_tick(Duration::from_millis(500));

        let results: Vec<(
            &Utf8PathBuf,
            anyhow::Result<Option<RecursiveClearExpansion>>,
        )> = path_to_input_rrds
            .par_iter()
            .map(|original_path| {
                let result = migrate_file_at(original_path, expand_recursive_clears);
                progress.inc(1);
                (original_path, result)
            })
            .collect();

        progress.finish_and_clear();

        let mut failures = Vec::new();
        for (path, result) in results {
            match result {
                Ok(Some(RecursiveClearExpansion {
                    num_recursive_rows: 0,
                    ..
                })) => {
                    try_eprintln!("{path}: no recursive clears")?;
                }
                Ok(Some(RecursiveClearExpansion {
                    num_recursive_rows,
                    num_added_rows,
                    num_entities_with_added_rows,
                    num_recursive_rows_with_later_flat_clear,
                })) => {
                    try_eprintln!(
                        "{path}: rewrote {} recursive clear(s), and added {} flat clear(s) to {} descendant(s)",
                        re_format::format_uint(num_recursive_rows),
                        re_format::format_uint(num_added_rows),
                        re_format::format_uint(num_entities_with_added_rows),
                    )?;
                    if 0 < num_recursive_rows_with_later_flat_clear {
                        try_eprintln!(
                            "⚠️ {path}: {} of these recursive clear(s) have a later flat clear on the same entity. The Viewer showed the data of their descendants again from that later clear on (https://github.com/rerun-io/rerun/issues/7631). That data now stays cleared.",
                            re_format::format_uint(num_recursive_rows_with_later_flat_clear),
                        )?;
                    }
                }
                Ok(None) => {}
                Err(err) => failures.push((path, err)),
            }
        }

        if failures.is_empty() {
            try_eprintln!(
                "✅ {} file(s) successfully migrated.",
                path_to_input_rrds.len()
            )?;
            Ok(())
        } else {
            let num_failures = failures.len();
            let _err = try_eprintln!("❌ Failed to migrate {num_failures}/{num_files} file(s):");
            let _err = try_eprintln!();
            for (path, err) in &failures {
                let _err = try_eprintln!("  {path}: {}\n", re_error::format(err));
            }
            anyhow::bail!("Failed to migrate {num_failures}/{num_files} file(s)");
        }
    }
}

/// Migrates the file in place, and keeps the original next to it as `.backup.rrd`.
///
/// A file that already has a `.backup.rrd` is not migrated again, but still gets its recursive
/// `Clear`s rewritten if `expand_recursive_clears` is set.
///
/// Returns what happened to the recursive `Clear`s of the file, if `expand_recursive_clears` is
/// set.
fn migrate_file_at(
    original_path: &Utf8PathBuf,
    expand_recursive_clears: bool,
) -> anyhow::Result<Option<RecursiveClearExpansion>> {
    // Rename `old_name.rrd` to `old_name.backup.rrd`:
    let backup_path = original_path.with_extension("backup.rrd");

    if backup_path.exists() {
        if !expand_recursive_clears {
            let _err = try_eprintln!(
                "Ignoring migration of {original_path}: {backup_path} already exists"
            );
            return Ok(None);
        }

        // Files migrated by an older version may have no RRD footer, which the rewrite needs.
        let migrated = tempfile::NamedTempFile::new_in(
            original_path
                .parent()
                .filter(|dir| !dir.as_str().is_empty())
                .unwrap_or_else(|| camino::Utf8Path::new(".")),
        )
        .with_context(|| format!("Couldn't create a temporary file next to {original_path:?}"))?;
        // The rewrite gives the output the permissions of its input.
        std::fs::metadata(original_path)
            .and_then(|metadata| migrated.as_file().set_permissions(metadata.permissions()))
            .with_context(|| format!("Couldn't copy permissions of {original_path:?}"))?;
        let migrated_path = Utf8PathBuf::try_from(migrated.path().to_path_buf())?;
        migrate_from_to(original_path, &migrated_path)?;
        return crate::rrd::expand_recursive_clears_file(&migrated_path, original_path)
            .map(|expansion| Some(expansion.unwrap_or_default()));
    }

    std::fs::rename(original_path, &backup_path)
        .with_context(|| format!("Couldn't rename {original_path:?} to {backup_path:?}"))?;

    let result = migrate_from_to(&backup_path, original_path).and_then(|()| {
        expand_recursive_clears
            .then(|| {
                crate::rrd::expand_recursive_clears_file(original_path, original_path)
                    .map(Option::unwrap_or_default)
            })
            .transpose()
    });

    if result.is_err() {
        // Restore:
        std::fs::rename(&backup_path, original_path).ok();
    }

    result
}

/// Stream-convert an rrd file
fn migrate_from_to(from_path: &Utf8PathBuf, to_path: &Utf8PathBuf) -> anyhow::Result<()> {
    let from_file =
        std::fs::File::open(from_path).with_context(|| format!("Failed to open {from_path:?}"))?;

    let decoder = re_log_encoding::DecoderApp::decode_eager(std::io::BufReader::new(from_file))?;

    let mut errors = indexmap::IndexSet::new();

    // TODO(#10730): if the legacy `StoreId` migration is removed from `Decoder`, this would break
    // the ability of `rrd migrate` as well. If we want to keep the ability to migrate here, then
    // the pre-#10730 app id caching mechanism must somehow be ported here.
    // TODO(ab): For pre-0.25 legacy data with `StoreId` missing their application id, the migration
    // in `Decoder` requires `SetStoreInfo` to arrive before the corresponding `ArrowMsg`. Ideally
    // this tool would cache orphan `ArrowMsg` until a matching `SetStoreInfo` arrives.
    // Decoding parses every chunk into a `ChunkBatch`, which migrates it to the current Sorbet
    // version; re-encoding the messages is the migration.
    let messages = decoder.into_iter().filter_map(|result| match result {
        Ok(msg) => Some(Ok(msg)),
        Err(err) => {
            errors.insert(err.to_string());
            None
        }
    });

    let new_file =
        std::fs::File::create(to_path).with_context(|| format!("Failed to create {to_path:?}"))?;

    let mut buffered_writer = std::io::BufWriter::new(new_file);

    re_log_encoding::Encoder::encode_into(
        CrateVersion::LOCAL,
        EncodingOptions::PROTOBUF_COMPRESSED,
        messages,
        &mut buffered_writer,
    )
    .with_context(|| format!("Failed to write new .rrd file to {to_path:?}"))?;

    if errors.is_empty() {
        Ok(())
    } else {
        anyhow::bail!("{}", errors.iter().join("\n"))
    }
}
