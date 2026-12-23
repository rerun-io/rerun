use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use re_protos::cloud::v1alpha1::ext::{LanceTable, StorageLocationAlias};

#[derive(Debug, thiserror::Error)]
pub enum StorageConfigError {
    #[error("invalid storage alias: {0}")]
    InvalidAlias(#[from] re_protos::cloud::v1alpha1::ext::InvalidStorageLocationAliasError),

    #[error("missing storage directory path")]
    EmptyPath,

    #[error("expected a directory path or file URL: {}", .0.display())]
    NotANativePath(PathBuf),

    #[error("expected ALIAS=PATH")]
    MissingAssignment,
}

/// The directory of a storage location that holds tables, next to `__files__`.
pub const TABLES_DIR: &str = "__tables__";

/// Whether the server may write into a storage directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Registration reads from the directory; write-access grants into it are refused.
    ReadOnly,
    ReadWrite,
}

/// A local directory configured for a storage alias at server startup.
#[derive(Clone, Debug)]
pub struct LocalStorageLocation {
    // Local configuration supports only the alias, directory and access policy, not all proto StorageLocation fields.
    alias: StorageLocationAlias,
    path: LocalStoragePath,
    access: Access,
}

/// A local directory path parsed from a native path or a file URL.
#[derive(Clone, Debug)]
pub struct LocalStoragePath(PathBuf);

impl LocalStorageLocation {
    pub fn new(alias: StorageLocationAlias, path: PathBuf) -> Result<Self, StorageConfigError> {
        Ok(Self {
            alias,
            path: path.try_into()?,
            access: Access::ReadWrite,
        })
    }

    pub fn default_at(path: LocalStoragePath) -> Result<Self, StorageConfigError> {
        Ok(Self {
            alias: StorageLocationAlias::try_new("default")?,
            path,
            access: Access::ReadWrite,
        })
    }

    /// Refuses writes into this directory, which must already exist; registration still reads from it.
    pub fn read_only(self) -> Self {
        Self {
            access: Access::ReadOnly,
            ..self
        }
    }
}

impl TryFrom<PathBuf> for LocalStoragePath {
    type Error = StorageConfigError;

    fn try_from(path: PathBuf) -> Result<Self, Self::Error> {
        if path.as_os_str().is_empty() {
            return Err(StorageConfigError::EmptyPath);
        }
        // Windows drive paths have a colon but are not URLs.
        let drive = matches!(
            path.components().next(),
            Some(std::path::Component::Prefix(_))
        );
        if !drive && let Some(value) = path.to_str() {
            match url::Url::parse(value) {
                Ok(url) if url.scheme() == "file" => {
                    return url
                        .to_file_path()
                        .map(Self)
                        .map_err(|()| StorageConfigError::NotANativePath(path));
                }
                Err(url::ParseError::RelativeUrlWithoutBase) => {}
                _ => return Err(StorageConfigError::NotANativePath(path)),
            }
        }
        Ok(Self(path))
    }
}

impl FromStr for LocalStoragePath {
    type Err = StorageConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        PathBuf::from(value).try_into()
    }
}

impl FromStr for LocalStorageLocation {
    type Err = StorageConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (alias, path) = value
            .split_once('=')
            .ok_or(StorageConfigError::MissingAssignment)?;
        Self::new(StorageLocationAlias::try_new(alias)?, path.into())
    }
}

/// A resolved storage directory and its access policy.
#[derive(Debug)]
pub struct StorageDir {
    /// Absolute, canonical, and UTF-8.
    pub path: PathBuf,
    pub access: Access,
}

#[derive(Debug)]
pub struct LocalStorageLocations {
    storage_locations: BTreeMap<StorageLocationAlias, StorageDir>,
    default_alias: StorageLocationAlias,
    _temp_dir: Option<tempfile::TempDir>,
}

impl LocalStorageLocations {
    /// The last handler or upload route using these locations drops the directory.
    pub fn temp() -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let location = LocalStorageLocation::default_at(LocalStoragePath(dir.path().into()))
            .map_err(io::Error::other)?;
        let mut locations = Self::new(vec![location])?;
        locations._temp_dir = Some(dir);
        Ok(locations)
    }

    pub fn new(locations: Vec<LocalStorageLocation>) -> io::Result<Self> {
        let mut storage_locations = BTreeMap::new();
        for LocalStorageLocation {
            alias,
            path,
            access,
        } in locations
        {
            if storage_locations.contains_key(&alias) {
                return Err(io::Error::other(format!(
                    "duplicate storage alias '{alias}'"
                )));
            }
            storage_locations.insert(
                alias,
                StorageDir {
                    path: path.0,
                    access,
                },
            );
        }
        let default_alias = StorageLocationAlias::try_new("default").map_err(io::Error::other)?;
        if let std::collections::btree_map::Entry::Vacant(entry) =
            storage_locations.entry(default_alias.clone())
        {
            // Match the native viewer's eframe storage directory for app ID "rerun".
            let dirs = directories::ProjectDirs::from("", "", "rerun").ok_or_else(|| {
                io::Error::other(
                    "cannot resolve the Rerun data directory; set --default-storage <PATH>",
                )
            })?;
            entry.insert(StorageDir {
                path: dirs.data_dir().join("default_storage"),
                access: Access::ReadWrite,
            });
        }

        for StorageDir { path, .. } in storage_locations.values_mut() {
            *path = std::path::absolute(&*path)?;
        }
        // Checked before any directory is created, so a rejected configuration leaves no trace.
        ensure_disjoint(&storage_locations)?;
        for (alias, StorageDir { path, access }) in &mut storage_locations {
            let resolved = match access {
                Access::ReadOnly => path.canonicalize().and_then(|canonical| {
                    if canonical.is_dir() {
                        Ok(canonical)
                    } else {
                        Err(io::ErrorKind::NotADirectory.into())
                    }
                }),
                Access::ReadWrite => {
                    std::fs::create_dir_all(&*path).and_then(|()| path.canonicalize())
                }
            };
            *path = resolved.map_err(|err| {
                let verb = match access {
                    Access::ReadOnly => "open read-only",
                    Access::ReadWrite => "initialize",
                };
                io::Error::new(
                    err.kind(),
                    format!(
                        "cannot {verb} storage directory '{alias}': {err}\nFile path: {}",
                        path.display()
                    ),
                )
            })?;
            if path.to_str().is_none() {
                return Err(io::Error::other(format!(
                    "storage directory for '{alias}' is not UTF-8"
                )));
            }
        }
        // Symlinks can make distinct configured paths resolve to the same directory.
        ensure_disjoint(&storage_locations)?;

        Ok(Self {
            storage_locations,
            default_alias,
            _temp_dir: None,
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = (&StorageLocationAlias, &StorageDir)> {
        self.storage_locations.iter()
    }

    pub fn default_alias(&self) -> &StorageLocationAlias {
        &self.default_alias
    }

    pub fn default_storage_dir(&self) -> &Path {
        &self.storage_locations[&self.default_alias].path
    }

    pub fn writable(
        &self,
        alias: Option<&StorageLocationAlias>,
    ) -> tonic::Result<(&StorageLocationAlias, &StorageDir)> {
        let (alias, dir) = self
            .get(alias)
            .ok_or_else(|| tonic::Status::invalid_argument("unknown storage location"))?;
        match dir.access {
            Access::ReadOnly => Err(tonic::Status::permission_denied(format!(
                "storage location '{alias}' is read-only"
            ))),
            Access::ReadWrite => Ok((alias, dir)),
        }
    }

    /// Where to create a new table: in `alias`, or in the default location when `None`.
    pub fn new_table(&self, alias: Option<&StorageLocationAlias>) -> tonic::Result<LanceTable> {
        let (alias, dir) = self.writable(alias)?;
        // The id avoids collisions, and any sanitization issue with the table name.
        let table_path = dir
            .path
            .join(TABLES_DIR)
            .join(re_tuid::Tuid::new().to_string());
        let table_url = url::Url::from_directory_path(table_path).map_err(|_err| {
            tonic::Status::internal(format!(
                "Failed to create table directory in {:?}",
                dir.path
            ))
        })?;
        Ok(LanceTable {
            table_url,
            storage_location: Some(alias.clone()),
        })
    }

    /// The location whose directory holds `path`, which must be canonical.
    pub fn containing(&self, path: &Path) -> Option<&StorageLocationAlias> {
        self.storage_locations
            .iter()
            .find_map(|(alias, dir)| path.starts_with(&dir.path).then_some(alias))
    }

    /// The default location when `alias` is `None`.
    pub fn get(
        &self,
        alias: Option<&StorageLocationAlias>,
    ) -> Option<(&StorageLocationAlias, &StorageDir)> {
        let alias = alias.unwrap_or(&self.default_alias);
        self.storage_locations.get_key_value(alias)
    }
}

/// A file must belong to exactly one storage location, so no two directories may be equal or nested.
fn ensure_disjoint(
    storage_locations: &BTreeMap<StorageLocationAlias, StorageDir>,
) -> io::Result<()> {
    for (index, (alias, dir)) in storage_locations.iter().enumerate() {
        for (other_alias, other) in storage_locations.iter().skip(index + 1) {
            if dir.path.starts_with(&other.path) || other.path.starts_with(&dir.path) {
                return Err(io::Error::other(format!(
                    "storage locations '{alias}' and '{other_alias}' have overlapping directories"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[test]
    fn cli_accepts_repeated_storage_and_preserves_paths() {
        let (file_url, expected_path) = cfg_select! {
            windows => ("file:///C:/my%20files", Path::new("C:/my files")),
            _ => ("file:///tmp/my%20files", Path::new("/tmp/my files")),
        };
        let args = crate::Args::try_parse_from([
            "server",
            "--storage",
            "inbox=./my files",
            "--storage",
            "archive=a=b",
            "--storage",
            &format!("recordings={file_url}"),
            "--default-storage",
            file_url,
        ])
        .unwrap();
        assert_eq!(args.storage[0].path.0, Path::new("./my files"));
        assert_eq!(args.storage[1].path.0, Path::new("a=b"));
        assert_eq!(args.storage[2].path.0, expected_path);
        assert_eq!(args.default_storage.unwrap().0, expected_path);
        for invalid in [
            "archive",
            "bad alias=dir",
            "archive=",
            "archive=https://example.org/data",
            "archive=file://[",
            "archive=http://",
        ] {
            assert!(
                crate::Args::try_parse_from(["server", "--storage", invalid]).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn default_storage_flag_selects_default_and_preserves_path() {
        let args = crate::Args::try_parse_from([
            "server",
            "--default-storage",
            "./my inbox=a",
            "--storage",
            "archive=./backup",
        ])
        .unwrap();
        let default = LocalStorageLocation::default_at(args.default_storage.unwrap()).unwrap();
        assert_eq!(default.alias.as_str(), "default");
        assert_eq!(default.path.0, Path::new("./my inbox=a"));
    }

    #[test]
    fn relative_default_resolves_from_working_directory() {
        let fixture = tempfile::tempdir_in(".").unwrap();
        let relative = PathBuf::from(fixture.path().file_name().unwrap()).join("runs");
        let location = LocalStorageLocation::new("default".parse().unwrap(), relative).unwrap();
        let storage_locations = LocalStorageLocations::new(vec![location]).unwrap();
        assert_eq!(
            storage_locations.default_storage_dir(),
            fixture.path().join("runs").canonicalize().unwrap()
        );
    }

    #[test]
    fn read_only_directory_must_exist() {
        let fixture = tempfile::tempdir().unwrap();
        let archive =
            LocalStorageLocation::new("archive".parse().unwrap(), fixture.path().join("archive"))
                .unwrap()
                .read_only();
        let default =
            LocalStorageLocation::new("default".parse().unwrap(), fixture.path().join("default"))
                .unwrap();
        let err = LocalStorageLocations::new(vec![archive, default]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(!fixture.path().join("archive").exists());
    }

    #[test]
    fn rejects_overlapping_storage_roots() {
        let fixture = tempfile::tempdir().unwrap();
        for (a, b) in [("root", "root"), ("root", "root/sub"), ("root/sub", "root")] {
            let locations = [("default", a), ("scratch", b)].map(|(alias, path)| {
                LocalStorageLocation::new(alias.parse().unwrap(), fixture.path().join(path))
                    .unwrap()
            });
            let err = LocalStorageLocations::new(locations.into()).unwrap_err();
            assert_eq!(
                err.to_string(),
                "storage locations 'default' and 'scratch' have overlapping directories"
            );
            assert!(!fixture.path().join("root").exists());
        }
    }

    #[test]
    fn rejects_duplicate_aliases_before_creating_directories() {
        for alias in ["default", "archive"] {
            let location: LocalStorageLocation = format!("{alias}=unused").parse().unwrap();
            let err = LocalStorageLocations::new(vec![location.clone(), location]).unwrap_err();
            assert_eq!(
                err.to_string(),
                format!("duplicate storage alias '{alias}'")
            );
        }
    }
}
