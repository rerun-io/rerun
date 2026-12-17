use re_viewer_context::viewer_url::ViewerUrl;

/// The general category of what a [`ViewerUrl`] opens.
///
/// Its [`std::fmt::Display`] is the name of the category, as shown in the UI.
#[derive(Clone, Copy)]
pub enum ViewerUrlCategory {
    Catalog,
    ChunkStoreBrowser,
    Dataset,

    /// A file on this machine.
    #[cfg(not(target_arch = "wasm32"))]
    File,

    /// A folder of datasets on a Rerun DB server, not a directory on this machine.
    Folder,

    HttpUrl,
    Recording,
    RerunDbEntry,
    RerunRelay,
    Segment,
    Selection,
    Settings,
    SeveralUrls,
    Table,
    WebEventListener,
}

impl std::fmt::Display for ViewerUrlCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Catalog => "Catalog",
            Self::ChunkStoreBrowser => "Chunk store browser",
            Self::Dataset => "Dataset",
            #[cfg(not(target_arch = "wasm32"))]
            Self::File => "File",
            Self::Folder => "Folder",
            Self::HttpUrl => "HTTP url",
            Self::Recording => "Recording",
            Self::RerunDbEntry => "Rerun DB entry",
            Self::RerunRelay => "Rerun Relay",
            Self::Segment => "Segment",
            Self::Selection => "Selection",
            Self::Settings => "Settings",
            Self::SeveralUrls => "Several URLs",
            Self::Table => "Table",
            Self::WebEventListener => "Web event listener",
        })
    }
}

/// A description of what happens when opening a [`ViewerUrl`].
pub struct ViewerUrlDescription {
    /// The general category of this URL.
    pub category: ViewerUrlCategory,

    /// The specific target of this URL if known.
    ///
    /// This is always shorter than the original URL.
    pub target_short: Option<String>,
}

impl std::fmt::Display for ViewerUrlDescription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            category,
            target_short,
        } = self;
        if let Some(target) = target_short {
            write!(f, "{category}: {target}")
        } else {
            write!(f, "{category}")
        }
    }
}

impl ViewerUrlDescription {
    pub fn from_url(open_url: &ViewerUrl) -> Self {
        match open_url {
            ViewerUrl::IntraRecordingSelection(item) => Self {
                category: ViewerUrlCategory::Selection,
                target_short: item.entity_path().map(|p| p.to_string()),
            },

            ViewerUrl::HttpUrl(url) => {
                let path = url.path();
                let rrd_file_name = path.split('/').next_back().map(|s| s.to_owned());

                Self {
                    category: ViewerUrlCategory::HttpUrl,
                    target_short: rrd_file_name,
                }
            }

            #[cfg(not(target_arch = "wasm32"))]
            ViewerUrl::FilePath(path) => Self {
                category: ViewerUrlCategory::File,
                target_short: path.file_name().map(|s| s.display().to_string()),
            },

            ViewerUrl::RedapDataset(uri) => {
                if let Some(segment_id) = &uri.segment_id {
                    Self {
                        category: ViewerUrlCategory::Segment,
                        target_short: Some(segment_id.as_str().to_owned()),
                    }
                } else {
                    Self {
                        category: ViewerUrlCategory::Dataset,
                        target_short: Some(uri.dataset_id.to_string()),
                    }
                }
            }

            ViewerUrl::RedapRelay(_) => Self {
                category: ViewerUrlCategory::RerunRelay,
                target_short: None,
            },

            ViewerUrl::RedapCatalog(uri) => Self {
                category: ViewerUrlCategory::Catalog,
                target_short: Some(uri.origin.host.to_string()),
            },

            ViewerUrl::RedapEntry(uri) => Self {
                category: ViewerUrlCategory::RerunDbEntry,
                target_short: Some(uri.entry_id.to_string()),
            },

            ViewerUrl::RedapFolder(uri) => Self {
                category: ViewerUrlCategory::Folder,
                target_short: Some(uri.path.clone()),
            },

            ViewerUrl::WebEventListener => Self {
                category: ViewerUrlCategory::WebEventListener,
                target_short: None,
            },

            ViewerUrl::WebViewer { url_parameters, .. } => {
                if url_parameters.len() == 1 {
                    Self::from_url(url_parameters.first())
                } else {
                    Self {
                        category: ViewerUrlCategory::SeveralUrls,
                        target_short: Some(format!("{} URLs", url_parameters.len())),
                    }
                }
            }

            ViewerUrl::Settings => Self {
                category: ViewerUrlCategory::Settings,
                target_short: None,
            },

            ViewerUrl::ChunkStoreBrowser { .. } => Self {
                category: ViewerUrlCategory::ChunkStoreBrowser,
                target_short: None,
            },

            ViewerUrl::LocalRecording(store_id) => Self {
                category: ViewerUrlCategory::Recording,
                target_short: Some(store_id.recording_id().to_string()),
            },

            ViewerUrl::LocalTable(table_id) => Self {
                category: ViewerUrlCategory::Table,
                target_short: Some(table_id.as_str().to_owned()),
            },
        }
    }
}
