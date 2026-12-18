use re_log_types::StoreId;

use crate::{
    CatalogUri, DEFAULT_REDAP_PORT, DEFAULT_RELAY_PORT, DatasetUri, EntryUri, Error, FolderUri,
    Fragment, Origin, RelayUri,
};

/// Parsed from `rerun://addr:port/recording/12345` or `rerun://addr:port/catalog`
#[derive(Debug, PartialEq, Eq, Clone, Hash)]
pub enum RedapUri {
    /// `/catalog` - also the default if there is no /endpoint
    Catalog(CatalogUri),

    /// `/entry/<entry_id>`
    Entry(EntryUri),

    /// `/folder/<dotted.path>` — a dataset-name prefix grouping.
    Folder(FolderUri),

    /// `/dataset/<dataset_id>[/<resource>]`
    Dataset(DatasetUri),

    /// `/relay`: a Rerun Relay, used to access another _local_ viewer.
    ///
    /// Parsing also accepts the older `/proxy`.
    Relay(RelayUri),
}

impl RedapUri {
    pub fn origin(&self) -> &Origin {
        match self {
            Self::Catalog(uri) => &uri.origin,
            Self::Entry(uri) => &uri.origin,
            Self::Folder(uri) => &uri.origin,
            Self::Dataset(uri) => &uri.origin,
            Self::Relay(uri) => &uri.origin,
        }
    }

    /// Return the parsed `#fragment` of the URI, if any.
    pub fn fragment(&self) -> Option<&Fragment> {
        match self {
            Self::Catalog(_) | Self::Relay(_) | Self::Entry(_) | Self::Folder(_) => None,
            Self::Dataset(dataset_uri) => Some(&dataset_uri.fragment),
        }
    }

    pub fn store_id(&self) -> Option<StoreId> {
        match self {
            Self::Catalog(_) | Self::Entry(_) | Self::Folder(_) | Self::Relay(_) => None,
            Self::Dataset(dataset_uri) => dataset_uri.store_id(),
        }
    }

    /// Parse a URI that may be written relative to `base`.
    ///
    /// An input carrying a scheme is parsed on its own and `base` is unused.
    /// Any other input is the path of a URI on `base` and starts with a `/`, as in
    /// `/dataset/<dataset_id>?segment_id=<segment_id>`.
    pub fn parse_with_base(base: &Origin, input: &str) -> Result<Self, Error> {
        use std::str::FromStr as _;

        if input.contains("://") {
            Self::from_str(input)
        } else if input.starts_with('/') {
            Self::from_str(&format!("{base}{input}"))
        } else {
            Err(Error::UnexpectedUri(input.to_owned()))
        }
    }
}

impl std::fmt::Display for RedapUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Catalog(uri) => write!(f, "{uri}"),
            Self::Entry(uri) => write!(f, "{uri}"),
            Self::Folder(uri) => write!(f, "{uri}"),
            Self::Dataset(uri) => write!(f, "{uri}"),
            Self::Relay(uri) => write!(f, "{uri}"),
        }
    }
}

impl std::str::FromStr for RedapUri {
    type Err = Error;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        // If someone manually visits `https://rerun.com/viewer?url=rerun+https://…` then
        // that `+` will be turned into a space. So let's gracefully handle that here:
        let input = &input
            .replace("rerun http", "rerun+http")
            .replace("rerun https", "rerun+https");

        let (origin, http_url) = Origin::replace_and_parse(input, Some(DEFAULT_REDAP_PORT))?;

        // :warning: We limit the amount of segments, which might need to be
        // adjusted when adding additional resources.
        let segments = http_url
            .path_segments()
            .ok_or_else(|| Error::UnexpectedBaseUrl(input.to_owned()))?
            .take(3)
            .filter(|s| !s.is_empty()) // handle trailing slashes
            .collect::<Vec<_>>();

        match segments.as_slice() {
            // `proxy` is the old name of `relay`, still accepted so that old links keep working.
            ["relay" | "proxy"] => {
                let (origin, _) = Origin::replace_and_parse(input, Some(DEFAULT_RELAY_PORT))?;
                Ok(Self::Relay(RelayUri::new(origin)))
            }

            ["catalog"] | [] => Ok(Self::Catalog(CatalogUri::new(origin))),

            ["entry", entry_id, ..] => {
                let entry_id =
                    re_log_types::EntryId::from_str(entry_id).map_err(Error::InvalidTuid)?;

                Ok(Self::Entry(EntryUri::new(origin, entry_id)))
            }

            ["folder", path, ..] => {
                let decoded = percent_encoding::percent_decode_str(path)
                    .decode_utf8()
                    .map_err(|source| Error::InvalidFolderPath {
                        input: (*path).to_owned(),
                        source,
                    })?;
                if decoded.is_empty() {
                    return Err(Error::UnexpectedUri("folder/".to_owned()));
                }
                Ok(Self::Folder(FolderUri::new(origin, decoded.into_owned())))
            }

            ["dataset", dataset_id, rest @ ..] => {
                let dataset_id = re_tuid::Tuid::from_str(dataset_id).map_err(Error::InvalidTuid)?;

                // Fall back to the default resource if the url names one we don't know,
                // which may happen for urls from prior/newer versions.
                let resource = rest
                    .first()
                    .and_then(|resource| crate::DatasetResource::from_str(resource).ok())
                    .unwrap_or_default();

                DatasetUri::new(origin, dataset_id, resource, &http_url).map(Self::Dataset)
            }
            [unknown, ..] => Err(Error::UnexpectedUri(format!("{unknown}/"))),
        }
    }
}

// --------------------------------

// Serialize as string:
impl serde::Serialize for RedapUri {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.to_string().serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for RedapUri {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse::<Self>()
            .map_err(|err| serde::de::Error::custom(err.to_string()))
    }
}

// --------------------------------

#[cfg(test)]
mod tests {
    use core::net::Ipv4Addr;
    use std::assert_matches;

    use re_log_types::{
        AbsoluteTimeRange, DataPath, EntityPath, EntityPathPart, TimeCell, TimeInt, Timeline,
    };
    use re_types_core::SegmentId;

    use super::*;
    use crate::{DatasetResource, Scheme, TimeSelection};

    #[test]
    fn scheme_conversion() {
        assert_eq!(Scheme::RerunHttps.as_http_scheme(), "https");
        assert_eq!(Scheme::RerunHttp.as_http_scheme(), "http");
    }

    #[test]
    fn origin_conversion() {
        let origin = crate::Origin {
            scheme: Scheme::RerunHttps,
            host: url::Host::Ipv4(Ipv4Addr::LOCALHOST),
            port: 1234,
        };
        assert_eq!(origin.as_url(), "https://127.0.0.1:1234");

        let origin = crate::Origin {
            scheme: Scheme::RerunHttp,
            host: url::Host::Ipv4(Ipv4Addr::LOCALHOST),
            port: 1234,
        };
        assert_eq!(origin.as_url(), "http://127.0.0.1:1234");

        let origin = crate::Origin {
            scheme: Scheme::RerunHttps,
            host: url::Host::Ipv4(Ipv4Addr::LOCALHOST),
            port: 1234,
        };
        assert_eq!(origin.as_url(), "https://127.0.0.1:1234");
    }

    #[test]
    fn test_entry_url_to_address() {
        let url = "rerun://127.0.0.1:1234/entry/1830B33B45B963E7774455beb91701ae";
        let address: RedapUri = url.parse().unwrap();

        let RedapUri::Entry(EntryUri { origin, entry_id }) = address else {
            panic!("Expected recording");
        };

        assert_eq!(origin.scheme, Scheme::RerunHttps);
        assert_eq!(origin.host, url::Host::<String>::Ipv4(Ipv4Addr::LOCALHOST));
        assert_eq!(origin.port, 1234);
        assert_eq!(
            entry_id,
            "1830B33B45B963E7774455beb91701ae".parse().unwrap(),
        );
    }

    /// An entry url with a trailing path segment still parses, so that urls from prior versions
    /// keep opening the entry.
    #[test]
    fn test_entry_url_trailing_path() {
        let url = "rerun://127.0.0.1:1234/entry/1830B33B45B963E7774455beb91701ae/whatever";

        let RedapUri::Entry(entry) = url.parse::<RedapUri>().unwrap() else {
            panic!("Expected an entry");
        };
        assert_eq!(
            entry.entry_id,
            "1830B33B45B963E7774455beb91701ae".parse().unwrap(),
        );
    }

    #[test]
    fn test_dataset_data_url_to_address() {
        let url =
            "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/data?segment_id=sid";
        let address: RedapUri = url.parse().unwrap();

        let RedapUri::Dataset(DatasetUri {
            origin,
            dataset_id,
            resource,
            segment_id,
            fragment,
        }) = address
        else {
            panic!("Expected recording");
        };

        assert_eq!(resource, DatasetResource::Segments);
        assert_eq!(origin.scheme, Scheme::RerunHttps);
        assert_eq!(origin.host, url::Host::<String>::Ipv4(Ipv4Addr::LOCALHOST));
        assert_eq!(origin.port, 1234);
        assert_eq!(
            dataset_id,
            "1830B33B45B963E7774455beb91701ae".parse().unwrap(),
        );
        assert_eq!(segment_id.as_ref().map(SegmentId::as_str), Some("sid"));
        assert_eq!(fragment, Default::default());
    }

    /// The resource a dataset url points at is a trailing path segment, and survives being
    /// formatted back into a url. The default resource is left out of the url entirely.
    #[test]
    fn test_dataset_url_resource_roundtrip() {
        for (url, expected_resource) in [
            (
                "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/schema",
                DatasetResource::Schema,
            ),
            (
                "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/assets?segment_id=robot_mesh",
                DatasetResource::Assets,
            ),
            (
                "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae?segment_id=robot_mesh",
                DatasetResource::Segments,
            ),
            (
                "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/assets",
                DatasetResource::Assets,
            ),
            (
                "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae",
                DatasetResource::Segments,
            ),
        ] {
            let uri: RedapUri = url.parse().unwrap();

            let RedapUri::Dataset(dataset) = &uri else {
                panic!("Expected a dataset");
            };
            assert_eq!(dataset.resource, expected_resource);

            assert_eq!(uri.to_string(), url);
        }
    }

    /// A resource we don't know falls back to the default one, so that urls from other versions
    /// still open the dataset.
    #[test]
    fn test_dataset_url_unknown_resource() {
        let url = "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/whatever?segment_id=sid";

        let RedapUri::Dataset(dataset) = url.parse::<RedapUri>().unwrap() else {
            panic!("Expected a dataset");
        };
        assert_eq!(dataset.resource, DatasetResource::default());
    }

    /// Test that `partition_id` still works for backward compatibility.
    #[test]
    fn test_dataset_data_url_legacy_partition_id() {
        let url =
            "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/data?partition_id=pid";
        let address: RedapUri = url.parse().unwrap();

        let RedapUri::Dataset(DatasetUri { segment_id, .. }) = address else {
            panic!("Expected recording");
        };

        // Legacy `partition_id` is parsed into `segment_id`.
        assert_eq!(segment_id.as_ref().map(SegmentId::as_str), Some("pid"));
    }

    /// Test that `segment_id` and `partition_id` together do not work.
    #[test]
    fn test_dataset_data_url_ambiguous_segment_id_partition_id() {
        let url = "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/data?partition_id=pid&segment_id=sid";
        let address: Result<RedapUri, _> = url.parse();

        assert_eq!(address, Err(Error::AmbiguousSegmentId));
    }

    #[test]
    fn test_dataset_data_url_with_fragment() {
        let url = "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/data?segment_id=sid#selection=/some/entity[#42]";
        let address: RedapUri = url.parse().unwrap();

        let RedapUri::Dataset(DatasetUri {
            origin,
            dataset_id,
            resource,
            segment_id,
            fragment,
        }) = address
        else {
            panic!("Expected recording");
        };

        assert_eq!(resource, DatasetResource::Segments);
        assert_eq!(origin.scheme, Scheme::RerunHttps);
        assert_eq!(origin.host, url::Host::<String>::Ipv4(Ipv4Addr::LOCALHOST));
        assert_eq!(origin.port, 1234);
        assert_eq!(
            dataset_id,
            "1830B33B45B963E7774455beb91701ae".parse().unwrap(),
        );
        assert_eq!(segment_id.as_ref().map(SegmentId::as_str), Some("sid"));
        assert_eq!(
            fragment,
            Fragment {
                selection: Some(DataPath {
                    entity_path: "/some/entity".into(),
                    instance: Some(42.into()),
                    component: None,
                }),
                ..Default::default()
            }
        );
    }

    /// Formatting a dataset url and parsing it back keeps a fragment that needs percent-encoding.
    #[test]
    fn test_dataset_url_fragment_round_trip() {
        let base_url =
            "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae?segment_id=sid";
        let base_uri: DatasetUri = base_url.parse().unwrap();

        let selection = |entity_path_part: &str| Fragment {
            selection: Some(DataPath {
                entity_path: EntityPath::from(vec![EntityPathPart::new(entity_path_part)]),
                instance: None,
                component: None,
            }),
            ..Default::default()
        };

        let test_cases = [
            (selection("my entity"), r"#selection=/my\%20entity"),
            (selection("load%41pct"), r"#selection=/load\%2541pct"),
            (
                selection("kamera_åäö"),
                "#selection=/kamera_%C3%A5%C3%A4%C3%B6",
            ),
            (
                Fragment {
                    when: Some((
                        "robot_time".into(),
                        TimeCell::from_duration_nanos(-8_013_100_001),
                    )),
                    ..Default::default()
                },
                "#when=robot_time@-8.013100001s",
            ),
            (
                Fragment {
                    time_selection: Some(TimeSelection {
                        timeline: Timeline::new_duration("robot_time"),
                        range: AbsoluteTimeRange::new(
                            TimeInt::new_temporal(1_000_100_000),
                            TimeInt::new_temporal(2_000_200_300),
                        ),
                    }),
                    ..Default::default()
                },
                "#time_selection=robot_time@+1.0001s..+2.0002003s",
            ),
        ];

        for (fragment, expected_fragment) in test_cases {
            let uri = DatasetUri {
                fragment,
                ..base_uri.clone()
            };
            let url = uri.to_string();

            assert_eq!(url, format!("{base_url}{expected_fragment}"));
            assert_eq!(url.parse::<RedapUri>().unwrap(), RedapUri::Dataset(uri));
        }
    }

    /// Durations in urls written by older viewers contain thousands separators.
    #[test]
    fn test_dataset_url_with_thousands_separator_in_duration() {
        let url = "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae?segment_id=sid#when=robot_time@+8.013\u{202f}100s";
        let address: RedapUri = url.parse().unwrap();

        let RedapUri::Dataset(DatasetUri { fragment, .. }) = address else {
            panic!("Expected a dataset");
        };

        assert_eq!(
            fragment,
            Fragment {
                when: Some((
                    "robot_time".into(),
                    TimeCell::from_duration_nanos(8_013_100_000),
                )),
                ..Default::default()
            }
        );
    }

    /// A fragment that does not decode to UTF-8 is dropped, and the rest of the url still parses.
    #[test]
    fn test_dataset_url_with_invalid_utf8_fragment() {
        let url = "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae?segment_id=sid#selection=/caf%E9";

        let RedapUri::Dataset(dataset) = url.parse::<RedapUri>().unwrap() else {
            panic!("Expected a dataset");
        };

        assert_eq!(
            dataset.segment_id.as_ref().map(SegmentId::as_str),
            Some("sid")
        );
        assert_eq!(dataset.fragment, Fragment::default());
    }

    #[test]
    fn test_dataset_data_url_with_broken_fragment() {
        let url = "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/data?segment_id=sid#focus=/some/entity[#42]";
        let address: RedapUri = url.parse().unwrap();

        let RedapUri::Dataset(DatasetUri {
            origin,
            dataset_id,
            resource,
            segment_id,
            fragment,
        }) = address
        else {
            panic!("Expected recording");
        };

        assert_eq!(resource, DatasetResource::Segments);
        assert_eq!(origin.scheme, Scheme::RerunHttps);
        assert_eq!(origin.host, url::Host::<String>::Ipv4(Ipv4Addr::LOCALHOST));
        assert_eq!(origin.port, 1234);
        assert_eq!(
            dataset_id,
            "1830B33B45B963E7774455beb91701ae".parse().unwrap(),
        );
        assert_eq!(segment_id.as_ref().map(SegmentId::as_str), Some("sid"));
        assert_eq!(fragment, Fragment::default());
    }

    /// A dataset url without a `segment_id` points at the dataset itself rather than at a segment
    /// to load.
    #[test]
    fn test_dataset_url_without_segment_id() {
        let url = "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae";

        let RedapUri::Dataset(dataset) = url.parse::<RedapUri>().unwrap() else {
            panic!("Expected a dataset");
        };
        assert_eq!(dataset.segment_id, None);
        assert_eq!(dataset.store_id(), None);
    }

    #[test]
    fn test_http_catalog_url_to_address() {
        let url = "rerun+http://127.0.0.1:50051/catalog";
        let address: RedapUri = url.parse().unwrap();
        assert_matches!(
            address,
            RedapUri::Catalog(CatalogUri {
                origin: Origin {
                    scheme: Scheme::RerunHttp,
                    host: url::Host::Ipv4(Ipv4Addr::LOCALHOST),
                    port: 50051
                },
            })
        );
    }

    #[test]
    fn test_https_catalog_url_to_address() {
        let url = "rerun+https://127.0.0.1:50051/catalog";
        let address: RedapUri = url.parse().unwrap();

        assert_matches!(
            address,
            RedapUri::Catalog(CatalogUri {
                origin: Origin {
                    scheme: Scheme::RerunHttps,
                    host: url::Host::Ipv4(Ipv4Addr::LOCALHOST),
                    port: 50051
                }
            })
        );
    }

    #[test]
    fn test_localhost_url() {
        let url = "rerun+http://localhost:51234/catalog";
        let address: RedapUri = url.parse().unwrap();

        assert_eq!(
            address,
            RedapUri::Catalog(CatalogUri {
                origin: Origin {
                    scheme: Scheme::RerunHttp,
                    host: url::Host::<String>::Domain("localhost".to_owned()),
                    port: 51234
                }
            })
        );
    }

    #[test]
    fn test_invalid_url() {
        let url = "http://wrong-scheme:1234/recording/12345";
        let address: Result<RedapUri, _> = url.parse();

        assert_matches!(address.unwrap_err(), super::Error::InvalidScheme);
    }

    #[test]
    fn test_invalid_path() {
        let url = "rerun://0.0.0.0:51234/redap/recordings/12345";
        let address: Result<RedapUri, _> = url.parse();

        assert_matches!(
            address.unwrap_err(),
            super::Error::UnexpectedUri(unknown) if &unknown == "redap/");
    }

    #[test]
    fn test_relay_endpoint() {
        let expected = RedapUri::Relay(RelayUri {
            origin: Origin {
                scheme: Scheme::RerunHttps,
                host: url::Host::Domain("localhost".to_owned()),
                port: 51234,
            },
        });

        for url in [
            "rerun://localhost:51234/relay",
            "rerun://localhost:51234/relay/",
            "rerun://localhost:51234/proxy",
            "rerun://localhost:51234/proxy/",
        ] {
            let address: RedapUri = url.parse().unwrap();
            assert_eq!(address, expected, "{url}");
            assert_eq!(
                address.to_string(),
                "rerun://localhost:51234/relay",
                "{url}"
            );
        }
    }

    #[test]
    fn test_relay_endpoint_with_space() {
        let url = "rerun http://127.0.0.1:9876/relay";
        let address: Result<RedapUri, _> = url.parse();

        let expected = RedapUri::Relay(RelayUri {
            origin: Origin {
                scheme: Scheme::RerunHttp,
                host: url::Host::Ipv4(Ipv4Addr::LOCALHOST),
                port: 9876,
            },
        });

        assert_eq!(address.unwrap(), expected);
    }

    #[test]
    fn test_default_localhost_port() {
        for (url, port) in [
            ("rerun://localhost/relay", DEFAULT_RELAY_PORT),
            ("rerun://localhost/proxy/", DEFAULT_RELAY_PORT),
            ("rerun://localhost/folder/relay_runs", DEFAULT_REDAP_PORT),
        ] {
            let address: RedapUri = url.parse().unwrap();
            assert_eq!(address.origin().port, port, "{url}");
        }
    }

    #[test]
    fn test_parsing() {
        let test_cases = [
            (
                "rerun://localhost/catalog",
                RedapUri::Catalog(CatalogUri {
                    origin: Origin {
                        scheme: Scheme::RerunHttps,
                        host: url::Host::Domain("localhost".to_owned()),
                        port: DEFAULT_REDAP_PORT,
                    },
                }),
            ),
            (
                "localhost",
                RedapUri::Catalog(CatalogUri {
                    origin: Origin {
                        scheme: Scheme::RerunHttp,
                        host: url::Host::Domain("localhost".to_owned()),
                        port: DEFAULT_REDAP_PORT,
                    },
                }),
            ),
            (
                "localhost/relay",
                RedapUri::Relay(RelayUri {
                    origin: Origin {
                        scheme: Scheme::RerunHttp,
                        host: url::Host::Domain("localhost".to_owned()),
                        port: DEFAULT_RELAY_PORT,
                    },
                }),
            ),
            (
                "127.0.0.1/proxy",
                RedapUri::Relay(RelayUri {
                    origin: Origin {
                        scheme: Scheme::RerunHttp,
                        host: url::Host::Ipv4(Ipv4Addr::LOCALHOST),
                        port: DEFAULT_RELAY_PORT,
                    },
                }),
            ),
            (
                "rerun+http://example.com",
                RedapUri::Catalog(CatalogUri {
                    origin: Origin {
                        scheme: Scheme::RerunHttp,
                        host: url::Host::Domain("example.com".to_owned()),
                        port: 80,
                    },
                }),
            ),
            (
                "rerun+https://example.com",
                RedapUri::Catalog(CatalogUri {
                    origin: Origin {
                        scheme: Scheme::RerunHttps,
                        host: url::Host::Domain("example.com".to_owned()),
                        port: 443,
                    },
                }),
            ),
            (
                "rerun://example.com",
                RedapUri::Catalog(CatalogUri {
                    origin: Origin {
                        scheme: Scheme::RerunHttps,
                        host: url::Host::Domain("example.com".to_owned()),
                        port: 443,
                    },
                }),
            ),
            (
                "rerun://example.com:420/catalog",
                RedapUri::Catalog(CatalogUri {
                    origin: Origin {
                        scheme: Scheme::RerunHttps,
                        host: url::Host::Domain("example.com".to_owned()),
                        port: 420,
                    },
                }),
            ),
        ];

        for (url, expected) in test_cases {
            assert_eq!(
                url.parse::<RedapUri>()
                    .unwrap_or_else(|err| panic!("Failed to parse url {url:}: {err}")),
                expected,
                "Url: {url:?}"
            );
        }
    }

    #[test]
    fn test_catalog_default() {
        let url = "rerun://localhost:51234";
        let address: Result<RedapUri, _> = url.parse();

        let expected = RedapUri::Catalog(CatalogUri {
            origin: Origin {
                scheme: Scheme::RerunHttps,
                host: url::Host::Domain("localhost".to_owned()),
                port: 51234,
            },
        });

        assert_eq!(address.unwrap(), expected);

        let url = "rerun://localhost:51234/";
        let address: Result<RedapUri, _> = url.parse();

        assert_eq!(address.unwrap(), expected);
    }

    #[test]
    fn test_custom_port() {
        let url = "rerun://localhost:123";

        let expected = RedapUri::Catalog(CatalogUri {
            origin: Origin {
                scheme: Scheme::RerunHttps,
                host: url::Host::Domain("localhost".to_owned()),
                port: 123,
            },
        });

        assert_eq!(url.parse::<RedapUri>().unwrap(), expected);
    }

    #[test]
    fn test_folder_endpoint_roundtrip() {
        let url = "rerun://localhost:51234/folder/perception.detection";
        let parsed: RedapUri = url.parse().unwrap();

        let RedapUri::Folder(folder_uri) = &parsed else {
            panic!("expected Folder variant, got {parsed:?}");
        };
        assert_eq!(folder_uri.path, "perception.detection");
        assert_eq!(folder_uri.origin.host.to_string(), "localhost");
        assert_eq!(folder_uri.origin.port, 51234);

        // Display → parse roundtrips back to the same URI.
        let displayed = parsed.to_string();
        let reparsed: RedapUri = displayed.parse().unwrap();
        assert_eq!(parsed, reparsed);
    }

    #[test]
    fn test_folder_endpoint_percent_encoded() {
        // Path containing a `/` must be percent-encoded as `%2F` to survive a roundtrip.
        let url = "rerun://localhost:51234/folder/odd%2Fname";
        let parsed: RedapUri = url.parse().unwrap();

        let RedapUri::Folder(folder_uri) = &parsed else {
            panic!("expected Folder variant, got {parsed:?}");
        };
        assert_eq!(folder_uri.path, "odd/name");

        let reparsed: RedapUri = parsed.to_string().parse().unwrap();
        assert_eq!(parsed, reparsed);
    }

    #[test]
    fn test_folder_endpoint_empty_path_rejected() {
        let url = "rerun://localhost:51234/folder/";
        let address: Result<RedapUri, _> = url.parse();
        assert!(address.is_err());
    }

    /// A value that carries its own scheme keeps the origin it names, whatever base it is
    /// resolved against.
    #[test]
    fn test_parse_with_base_keeps_absolute_uri() {
        let base: Origin = "rerun+http://localhost:1234".parse().unwrap();
        let url =
            "rerun+http://example.com:9999/dataset/1830B33B45B963E7774455beb91701ae?segment_id=seg";

        assert_eq!(
            RedapUri::parse_with_base(&base, url).unwrap(),
            url.parse::<RedapUri>().unwrap()
        );
    }

    /// A path picks up the base origin, whichever endpoint it names.
    #[test]
    fn test_parse_with_base_resolves_a_path() {
        let base: Origin = "rerun+http://localhost:1234".parse().unwrap();

        let parsed = RedapUri::parse_with_base(
            &base,
            "/dataset/1830B33B45B963E7774455beb91701ae?segment_id=my_segment",
        )
        .unwrap();

        assert_eq!(
            parsed,
            RedapUri::Dataset(DatasetUri {
                origin: base.clone(),
                dataset_id: "1830B33B45B963E7774455beb91701ae".parse().unwrap(),
                resource: DatasetResource::Segments,
                segment_id: Some(SegmentId::from("my_segment")),
                fragment: Fragment::default(),
            })
        );

        assert_eq!(
            RedapUri::parse_with_base(&base, "/entry/00000000000000000000000000000001").unwrap(),
            "rerun+http://localhost:1234/entry/00000000000000000000000000000001"
                .parse()
                .unwrap()
        );
    }

    /// A value that is no path at all does not resolve, including one without the leading `/`.
    #[test]
    fn test_parse_with_base_rejects_a_non_path() {
        let base: Origin = "rerun+http://localhost:1234".parse().unwrap();

        for input in [
            "",
            "not a uri",
            "dataset/1830B33B45B963E7774455beb91701ae",
            "/nonesuch/1234",
        ] {
            assert!(
                RedapUri::parse_with_base(&base, input).is_err(),
                "input: {input:?}"
            );
        }
    }
}
