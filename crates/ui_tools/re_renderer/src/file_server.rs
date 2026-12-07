/// A macro to read the contents of a file on disk, and resolve #import clauses as required.
///
/// - If `load_shaders_from_disk` is disabled, this will behave like the standard [`include_str`]
///   macro.
/// - If `load_shaders_from_disk` is enabled, this will actually load the specified path through
///   our [`FileServer`], and keep watching for changes in the background (both the root file
///   and whatever direct and indirect dependencies it may have through #import clauses).
#[macro_export]
#[cfg(load_shaders_from_disk)]
macro_rules! include_file {
    ($path:expr $(,)?) => {{
        // Native debug build: we have access to the disk both while building and while running,
        // so shaders are read from the source tree and watched for hot reloading.

        // TODO(andreas): Creating the resolver here again wasteful and hacky - should use resolver from render context for shaders.
        let mut resolver = $crate::new_recommended_file_resolver();

        // `env!` expands in the calling crate, which is the crate `file!()` lives in.
        let manifest_dir = env!("CARGO_MANIFEST_DIR");

        use $crate::external::anyhow::Context as _;
        $crate::crate_relative_path(manifest_dir, file!(), $path)
            .with_context(|| format!("not inside the crate at {manifest_dir:?}"))
            .and_then(|path| {
                let path = ::std::path::Path::new(manifest_dir).join(path);
                $crate::FileServer::get_mut(|fs| fs.watch(&mut resolver, &path, false))
                    .with_context(|| format!("failed to import physical path {path:?}"))
            })
            .with_context(|| format!("include_file!({:?}) failed\nFile path: {}", $path, file!()))
            .unwrap()
    }};
}

#[macro_export]
#[cfg(not(load_shaders_from_disk))]
macro_rules! include_file {
    ($path:expr $(,)?) => {{
        // `env!` expands in the calling crate, which is the crate `file!()` lives in.
        let manifest_dir = env!("CARGO_MANIFEST_DIR");

        use $crate::FileSystem as _;
        use $crate::external::anyhow::Context as _;
        $crate::crate_relative_path(manifest_dir, file!(), $path)
            .with_context(|| format!("not inside the crate at {manifest_dir:?}"))
            .and_then(|path| {
                // The virtual filesystem is keyed by paths relative to `re_renderer`'s root, so
                // this only finds shaders that `re_renderer` itself embeds.
                $crate::get_filesystem()
                    .canonicalize(&path)
                    .with_context(|| format!("failed to import virtual path {path:?}"))
            })
            .with_context(|| format!("include_file!({:?}) failed\nFile path: {}", $path, file!()))
            .unwrap()
    }};
}

// ---

/// Resolves `relative` against the directory of `file`, and returns the result relative to the
/// root of the crate at `manifest_dir`.
///
/// `file` is a `file!()` path from that crate.
/// It is relative to the workspace root when building inside a workspace, absolute otherwise, and
/// `--remap-path-prefix` (used by build caches) may rewrite its prefix, so it does not necessarily
/// start with `manifest_dir`.
/// The crate's directory name and everything after it survive a remap, which is how the crate is
/// found.
///
/// Returns `None` for an absolute `file` that is not inside the crate.
#[doc(hidden)]
pub fn crate_relative_path(
    manifest_dir: &str,
    file: &str,
    relative: &str,
) -> Option<std::path::PathBuf> {
    // `Path` only splits on `/` on wasm, while a Windows host hands us `\` paths.
    let file = file.replace('\\', "/");
    let manifest_dir = manifest_dir.replace('\\', "/");
    let manifest_dir = manifest_dir.trim_end_matches('/');
    let crate_dir_name = manifest_dir.rsplit('/').next().unwrap_or(manifest_dir);
    let is_absolute = file.starts_with('/') || file.as_bytes().get(1) == Some(&b':');

    let in_crate = file
        .strip_prefix(&format!("{manifest_dir}/"))
        .or_else(|| {
            file.rsplit_once(&format!("/{crate_dir_name}/"))
                .map(|(_, in_crate)| in_crate)
        })
        .or_else(|| file.strip_prefix(&format!("{crate_dir_name}/")))
        // A relative path is relative to the workspace root, so without the crate's directory
        // name in it, the crate is the workspace root.
        .or_else(|| (!is_absolute).then_some(file.as_str()))?;

    Some(
        std::path::Path::new(in_crate)
            .parent()
            .unwrap_or_else(|| std::path::Path::new(""))
            .join(relative.replace('\\', "/")),
    )
}

pub use self::file_server_impl::FileServer;

#[cfg(load_shaders_from_disk)]
mod file_server_impl {
    use std::path::{Path, PathBuf};

    use ahash::{HashMap, HashSet};
    use anyhow::Context as _;
    use crossbeam::channel::Receiver;
    use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as _};
    use parking_lot::RwLock;

    use crate::{FileResolver, FileSystem};

    /// The global [`FileServer`].
    static FILE_SERVER: RwLock<Option<FileServer>> = RwLock::new(None);

    /// A file server capable of watching filesystem events in the background and
    /// resolve #import clauses in files.
    pub struct FileServer {
        watcher: RecommendedWatcher,
        events_rx: Receiver<Event>,
        file_watch_count: HashMap<PathBuf, usize>,
    }

    // Private details
    impl FileServer {
        fn new() -> anyhow::Result<Self> {
            let (events_tx, events_rx) = crossbeam::channel::bounded(32 * 1024);

            let watcher = notify::recommended_watcher(move |res| match res {
                Ok(event) => {
                    if let Err(err) = re_quota_channel::send_crossbeam(&events_tx, event) {
                        re_log::error!(%err, "filesystem watcher disconnected, discarding event");
                    }
                }
                Err(err) => {
                    re_log::error!(%err, "filesystem watcher failure");
                }
            })?;

            Ok(Self {
                watcher,
                events_rx,
                file_watch_count: HashMap::default(),
            })
        }
    }

    // Singleton API
    impl FileServer {
        /// Returns a reference to the global `FileServer`.
        pub fn get<T>(mut f: impl FnMut(&Self) -> T) -> T {
            if let Some(fs) = FILE_SERVER.read().as_ref() {
                return f(fs);
            }

            {
                let mut global = FILE_SERVER.write();
                if global.is_none() {
                    // NOTE: expect() is more than enough here, considering this can only
                    // happen in debug builds.
                    let fs = Self::new().expect("failed to initialize FileServer singleton");
                    *global = Some(fs);
                }
            }

            f(FILE_SERVER.read().as_ref().unwrap())
        }

        /// Returns a mutable reference to the global `FileServer`.
        pub fn get_mut<T>(mut f: impl FnMut(&mut Self) -> T) -> T {
            let mut global = FILE_SERVER.write();

            if global.is_none() {
                // NOTE: expect() is more than enough here, considering this can only
                // happen in debug builds.
                let fs = Self::new().expect("failed to initialize FileServer singleton");
                *global = Some(fs);
            }

            f(global.as_mut().unwrap())
        }
    }

    // Public API
    impl FileServer {
        /// Starts watching for file events at the given `path`.
        ///
        /// The given `path` is canonicalized.
        pub fn watch<Fs: FileSystem>(
            &mut self,
            resolver: &FileResolver<Fs>,
            path: impl AsRef<Path>,
            recursive: bool,
        ) -> anyhow::Result<PathBuf> {
            let path = std::fs::canonicalize(path.as_ref())?;

            match self.file_watch_count.entry(path.clone()) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    *entry.get_mut() += 1;
                    return Ok(path);
                }
                std::collections::hash_map::Entry::Vacant(entry) => entry.insert(1),
            };

            self.watcher
                .watch(
                    path.as_ref(),
                    if recursive {
                        RecursiveMode::Recursive
                    } else {
                        RecursiveMode::NonRecursive
                    },
                )
                .with_context(|| format!("couldn't watch file at {path:?}"))?;

            // Watch all of its imported dependencies too!
            {
                let imports = resolver
                    .populate(&path)
                    .with_context(|| format!("couldn't resolve imports for file at {path:?}"))?
                    .imports;

                for path in imports {
                    self.watcher
                        .watch(path.as_ref(), RecursiveMode::NonRecursive)
                        .with_context(|| format!("couldn't watch file at {path:?}"))?;
                }
            }

            Ok(path)
        }

        /// Stops watching for file events at the given `path`.
        pub fn unwatch(&mut self, path: impl AsRef<Path>) -> anyhow::Result<()> {
            let path = std::fs::canonicalize(path.as_ref())?;

            match self.file_watch_count.entry(path.clone()) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    *entry.get_mut() -= 1;
                    if *entry.get() == 0 {
                        entry.remove();
                    }
                }
                std::collections::hash_map::Entry::Vacant(_) => {
                    anyhow::bail!("The path {path:?} was not or no longer watched");
                }
            }

            self.watcher
                .unwatch(path.as_ref())
                .with_context(|| format!("couldn't unwatch file at {path:?}"))
        }

        /// Coalesces all filesystem events since the last call to `collect`,
        /// and returns a set of all modified paths.
        pub fn collect<Fs: FileSystem>(&mut self, resolver: &FileResolver<Fs>) -> HashSet<PathBuf> {
            fn canonicalize_opt(path: impl AsRef<Path>) -> Option<PathBuf> {
                let path = path.as_ref();
                std::fs::canonicalize(path)
                    .map_err(|err| re_log::error!(%err, ?path, "couldn't canonicalize path"))
                    .ok()
            }

            let paths: HashSet<PathBuf> = self
                .events_rx
                .try_iter()
                .flat_map(|ev| {
                    use notify::EventKind;
                    match ev.kind {
                        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any => ev
                            .paths
                            .into_iter()
                            .filter_map(canonicalize_opt)
                            .collect::<Vec<_>>(),
                        EventKind::Access(_) | EventKind::Remove(_) | EventKind::Other => {
                            Vec::new()
                        }
                    }
                })
                .collect();

            // A file has been modified, which means it might have new import clauses now!
            //
            // On the other hand, we don't care whether a file has dropped one of its imported
            // dependencies: worst case we'll watch a file that's not used anymore, that's
            // not an issue.
            #[expect(clippy::iter_over_hash_type)]
            // Each path is re-watched independently; errors are logged, not propagated.
            for path in &paths {
                if let Err(err) = self.watch(resolver, path, false) {
                    re_log::error!(err=%re_error::format(err), "couldn't watch imported dependency");
                }
            }

            paths
        }
    }
}

#[cfg(not(load_shaders_from_disk))]
mod file_server_impl {
    use std::path::PathBuf;

    use ahash::HashSet;

    use crate::{FileResolver, FileSystem};

    /// A noop implementation of a `FileServer`.
    pub struct FileServer;

    impl FileServer {
        pub fn get<T>(mut f: impl FnMut(&Self) -> T) -> T {
            f(&Self)
        }

        pub fn get_mut<T>(mut f: impl FnMut(&mut Self) -> T) -> T {
            f(&mut Self)
        }

        #[expect(clippy::needless_pass_by_ref_mut, clippy::unused_self)]
        pub fn collect<Fs: FileSystem>(
            &mut self,
            _resolver: &FileResolver<Fs>,
        ) -> HashSet<PathBuf> {
            Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::crate_relative_path;

    const MANIFEST_DIR: &str = "/home/me/.cargo/registry/src/index.crates.io-0/re_renderer-0.45.0";
    const WORKSPACE_MANIFEST_DIR: &str = "/home/me/rerun/crates/ui_tools/re_renderer";
    const SHADER: &str = "../../shader/lines.wgsl";
    const EXPECTED: &str = "src/renderer/../../shader/lines.wgsl";

    fn resolve(manifest_dir: &str, file: &str) -> Option<PathBuf> {
        crate_relative_path(manifest_dir, file, SHADER)
    }

    #[test]
    fn absolute_path_under_the_manifest_dir() {
        let file = format!("{MANIFEST_DIR}/src/renderer/lines.rs");
        assert_eq!(resolve(MANIFEST_DIR, &file).unwrap(), Path::new(EXPECTED));
    }

    #[test]
    fn path_relative_to_the_workspace_root() {
        let file = "crates/ui_tools/re_renderer/src/renderer/lines.rs";
        assert_eq!(
            resolve(WORKSPACE_MANIFEST_DIR, file).unwrap(),
            Path::new(EXPECTED)
        );
    }

    #[test]
    fn remapped_path_prefix() {
        let file =
            "/kache/.cargo/registry/src/index.crates.io-0/re_renderer-0.45.0/src/renderer/lines.rs";
        assert_eq!(resolve(MANIFEST_DIR, file).unwrap(), Path::new(EXPECTED));
    }

    #[test]
    fn remapped_workspace_path() {
        let file = "/kache/workspace/crates/ui_tools/re_renderer/src/renderer/lines.rs";
        assert_eq!(
            resolve(WORKSPACE_MANIFEST_DIR, file).unwrap(),
            Path::new(EXPECTED)
        );
    }

    #[test]
    fn crate_dir_is_the_workspace_root() {
        let manifest_dir = "/home/me/re_renderer";
        assert_eq!(
            resolve(manifest_dir, "src/renderer/lines.rs").unwrap(),
            Path::new(EXPECTED)
        );
        assert_eq!(
            resolve(manifest_dir, "re_renderer/src/renderer/lines.rs").unwrap(),
            Path::new(EXPECTED)
        );
    }

    #[test]
    fn caller_in_another_crate() {
        let manifest_dir = "/home/me/rerun/examples/rust/custom_visualizer";
        let file = "examples/rust/custom_visualizer/src/height_field_renderer.rs";
        assert_eq!(
            crate_relative_path(manifest_dir, file, "../shader/height_field.wgsl").unwrap(),
            Path::new("src/../shader/height_field.wgsl")
        );
    }

    #[test]
    fn caller_outside_src() {
        let file = "crates/ui_tools/re_renderer/tests/render.rs";
        assert_eq!(
            crate_relative_path(WORKSPACE_MANIFEST_DIR, file, "../shader/lines.wgsl").unwrap(),
            Path::new("tests/../shader/lines.wgsl")
        );
    }

    #[test]
    fn windows_separators() {
        let manifest_dir = r"C:\Users\me\rerun\crates\ui_tools\re_renderer";
        let file = r"crates\ui_tools\re_renderer\src\renderer\lines.rs";
        assert_eq!(resolve(manifest_dir, file).unwrap(), Path::new(EXPECTED));
    }

    #[test]
    fn absolute_path_outside_the_crate() {
        assert_eq!(resolve(MANIFEST_DIR, "/somewhere/else/lines.rs"), None);
        assert_eq!(resolve(MANIFEST_DIR, "/somewhere/else/src/lines.rs"), None);
        assert_eq!(
            resolve(MANIFEST_DIR, r"C:\somewhere\else\src\lines.rs"),
            None
        );
    }

    #[test]
    fn deepest_crate_dir_name_wins() {
        let manifest_dir = "/home/me/re_renderer/crates/re_renderer";
        let file = "/kache/home/re_renderer/crates/re_renderer/src/renderer/lines.rs";
        assert_eq!(resolve(manifest_dir, file).unwrap(), Path::new(EXPECTED));
    }
}
