use super::*;

use futures::TryStreamExt as _;
use re_protos::cloud::v1alpha1::GetAssetsForSegmentRequest;
use re_protos::headers::RerunHeadersInjectorExt as _;

fn build_handler() -> RerunCloudHandler {
    let build_info = re_build_info::cargo_build_info!();
    cfg_select! {
        target_arch = "wasm32" => RerunCloudHandlerBuilder::new(build_info).build(),
        _ => RerunCloudHandlerBuilder::new_temporary(build_info).build().expect("failed to build handler"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn default_storage_survives_handler_shutdown() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("inbox");
    let handler = RerunCloudHandlerBuilder::new_with_storage(
        re_build_info::cargo_build_info!(),
        vec![crate::LocalStorageLocation::new("default".parse().unwrap(), root.clone()).unwrap()],
    )
    .build()
    .unwrap();
    assert_eq!(handler.default_storage_dir(), root.canonicalize().unwrap());
    let marker = root.join("existing");
    std::fs::write(&marker, b"keep").unwrap();
    drop(handler);
    assert_eq!(std::fs::read(marker).unwrap(), b"keep");
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn storage_locations_report_the_default_for_every_kind() {
    let handler = build_handler();
    let default = handler
        .settings
        .storage_locations
        .default_alias()
        .to_string();

    let response = handler
        .get_storage_locations(tonic::Request::new(
            re_protos::cloud::v1alpha1::GetStorageLocationsRequest {},
        ))
        .await
        .unwrap()
        .into_inner();

    #[expect(deprecated, reason = "older clients only read `default_alias`")]
    let single_default = response.default_alias;
    assert_eq!(single_default, default);
    assert_eq!(response.file_default_alias, default);
    assert_eq!(response.table_default_alias, default);
}

#[cfg(all(feature = "lance", not(target_arch = "wasm32")))]
async fn create_table(
    handler: &RerunCloudHandler,
    name: &str,
    provider_details: Option<ext::LanceTable>,
    storage_location: Option<&str>,
) -> tonic::Result<ext::LanceTable> {
    let request = CreateTableEntryRequest {
        name: EntryName::new(name).unwrap(),
        schema: arrow::datatypes::Schema::new_with_metadata(
            vec![arrow::datatypes::Field::new(
                "id",
                arrow::datatypes::DataType::Int64,
                false,
            )],
            Default::default(),
        ),
        provider_details: provider_details.map(ProviderDetails::LanceTable),
        storage_location: storage_location.map(|alias| alias.parse().unwrap()),
    };
    let response: CreateTableEntryResponse = handler
        .create_table_entry(tonic::Request::new(request.try_into().unwrap()))
        .await?
        .into_inner()
        .try_into()
        .unwrap();
    match response.table.provider_details {
        ProviderDetails::LanceTable(table) => Ok(table),
        ProviderDetails::SystemTable(_) => panic!("expected a Lance table"),
    }
}

/// A handler over writable `default` and `scratch` locations and a read-only `archive` one,
/// each a directory of the returned root.
#[cfg(all(feature = "lance", not(target_arch = "wasm32")))]
fn handler_with_table_locations() -> (tempfile::TempDir, std::path::PathBuf, RerunCloudHandler) {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("archive")).unwrap();
    let location = |alias: &str| {
        crate::LocalStorageLocation::new(alias.parse().unwrap(), root.join(alias)).unwrap()
    };
    let handler = RerunCloudHandlerBuilder::new_with_storage(
        re_build_info::cargo_build_info!(),
        vec![
            location("default"),
            location("scratch"),
            location("archive").read_only(),
        ],
    )
    .build()
    .unwrap();
    (fixture, root, handler)
}

#[cfg(all(feature = "lance", not(target_arch = "wasm32")))]
#[tokio::test]
async fn tables_are_created_in_the_requested_or_default_storage_location() {
    let (_fixture, root, handler) = handler_with_table_locations();

    for (name, requested, alias) in [
        ("in_default", None, "default"),
        ("in_scratch", Some("scratch"), "scratch"),
    ] {
        let table = create_table(&handler, name, None, requested).await.unwrap();

        assert_eq!(table.storage_location.unwrap().as_str(), alias);
        let path = table.table_url.to_file_path().unwrap();
        assert!(path.is_dir());
        assert_eq!(
            path.parent().unwrap().canonicalize().unwrap(),
            root.join(alias).join(crate::storage::TABLES_DIR)
        );
    }
}

#[cfg(all(feature = "lance", not(target_arch = "wasm32")))]
#[tokio::test]
async fn tables_are_refused_in_a_read_only_storage_location() {
    let (_fixture, root, handler) = handler_with_table_locations();

    let refused = create_table(&handler, "in_archive", None, Some("archive"))
        .await
        .unwrap_err();

    assert_eq!(refused.code(), tonic::Code::PermissionDenied);
    assert!(
        !root
            .join("archive")
            .join(crate::storage::TABLES_DIR)
            .exists()
    );
}

#[cfg(all(feature = "lance", not(target_arch = "wasm32")))]
#[tokio::test]
async fn tables_are_refused_in_an_unknown_storage_location() {
    let (_fixture, _root, handler) = handler_with_table_locations();

    let refused = create_table(&handler, "nowhere", None, Some("nowhere"))
        .await
        .unwrap_err();

    assert_eq!(refused.code(), tonic::Code::InvalidArgument);
}

#[cfg(all(feature = "lance", not(target_arch = "wasm32")))]
#[tokio::test]
async fn a_table_url_cannot_be_combined_with_a_storage_location() {
    let (_fixture, root, handler) = handler_with_table_locations();
    let at_url = ext::LanceTable {
        table_url: url::Url::from_directory_path(root.join("elsewhere")).unwrap(),
        storage_location: None,
    };

    let refused = create_table(&handler, "both", Some(at_url), Some("scratch"))
        .await
        .unwrap_err();

    assert_eq!(refused.code(), tonic::Code::InvalidArgument);
}

/// The alias of a table is the server's to set: one sent along with a table URL is dropped.
#[cfg(all(feature = "lance", not(target_arch = "wasm32")))]
#[tokio::test]
async fn a_table_created_at_a_url_reports_no_storage_location() {
    let (_fixture, root, handler) = handler_with_table_locations();
    let table_url = url::Url::from_directory_path(root.join("elsewhere")).unwrap();
    let claimed = ext::LanceTable {
        table_url: table_url.clone(),
        storage_location: Some("archive".parse().unwrap()),
    };

    let table = create_table(&handler, "at_url", Some(claimed), None)
        .await
        .unwrap();

    assert_eq!(table.table_url, table_url);
    assert_eq!(table.storage_location, None);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn registration_selectors_validate_before_expanding_prefixes() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("inbox");
    let sibling = fixture.path().join("inbox-other");
    std::fs::create_dir_all(&sibling).unwrap();
    let handler = RerunCloudHandlerBuilder::new_with_storage(
        re_build_info::cargo_build_info!(),
        vec![crate::LocalStorageLocation::new("default".parse().unwrap(), root.clone()).unwrap()],
    )
    .build()
    .unwrap();
    let default = Some("default".parse().unwrap());
    let missing = Some("missing".parse().unwrap());
    let file_url = |path: &std::path::Path| url::Url::from_file_path(path).unwrap();

    let inside = DataSource::new_rrd_url(file_url(&root.join("missing.rrd")), default.clone());
    assert!(handler.resolve_data_sources(&[inside]).await.is_ok());
    let recording = root.join("run%20one.rrd");
    std::fs::write(&recording, b"content").unwrap();
    let mut valid_prefix = DataSource::new_rrd_url(
        url::Url::from_directory_path(&root).unwrap(),
        default.clone(),
    );
    valid_prefix.is_prefix = true;
    let resolved = handler.resolve_data_sources(&[valid_prefix]).await.unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].storage_url.to_file_path().unwrap(), recording);
    let outside = DataSource::new_rrd_url(file_url(&sibling.join("a.rrd")), default.clone());
    assert_eq!(
        handler
            .resolve_data_sources(&[outside])
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
    let unscoped = DataSource::new_rrd_url(file_url(&sibling.join("a.rrd")), None);
    assert!(handler.resolve_data_sources(&[unscoped]).await.is_ok());
    let unknown = DataSource::new_rrd_url(file_url(&root.join("a.rrd")), missing);
    let mut prefix =
        DataSource::new_rrd_url(file_url(&root.join("does-not-exist")), default.clone());
    prefix.is_prefix = true;
    let err = handler
        .resolve_data_sources(&[prefix, unknown])
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::InvalidArgument);
    assert!(err.message().contains("unknown storage location"));
    let memory = DataSource::new_rrd_url("memory:///store/123".parse().unwrap(), default);
    assert_eq!(
        handler
            .resolve_data_sources(&[memory])
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
}

/// A source that names no storage location gets the one whose directory holds its file.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn registration_finds_the_storage_location_of_a_file() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("inbox");
    let outside = fixture.path().join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let handler = RerunCloudHandlerBuilder::new_with_storage(
        re_build_info::cargo_build_info!(),
        vec![crate::LocalStorageLocation::new("default".parse().unwrap(), root.clone()).unwrap()],
    )
    .build()
    .unwrap();
    std::fs::write(root.join("a.rrd"), b"content").unwrap();
    std::fs::write(outside.join("a.rrd"), b"content").unwrap();
    let source = |path: &std::path::Path| {
        DataSource::new_rrd_url(url::Url::from_file_path(path).unwrap(), None)
    };
    let mut prefix = DataSource::new_rrd_url(url::Url::from_directory_path(&root).unwrap(), None);
    prefix.is_prefix = true;

    let resolved = handler
        .resolve_data_sources(&[
            source(&root.join("a.rrd")),
            prefix,
            source(&outside.join("a.rrd")),
            source(&root.join("missing.rrd")),
            DataSource::new_rrd_url("memory:///store/123".parse().unwrap(), None),
        ])
        .await
        .unwrap();

    let default = Some("default".parse().unwrap());
    assert_eq!(
        resolved
            .into_iter()
            .map(|source| source.storage_location)
            .collect::<Vec<_>>(),
        [default.clone(), default, None, None, None]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn registration_rejects_symlinks_outside_selected_root() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("root");
    let outside = fixture.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("a.rrd"), b"content").unwrap();
    let handler = RerunCloudHandlerBuilder::new_with_storage(
        re_build_info::cargo_build_info!(),
        vec![crate::LocalStorageLocation::new("default".parse().unwrap(), root.clone()).unwrap()],
    )
    .build()
    .unwrap();
    std::os::unix::fs::symlink(outside.join("a.rrd"), root.join("link.rrd")).unwrap();
    let alias = Some("default".parse().unwrap());
    let file = DataSource::new_rrd_url(
        url::Url::from_file_path(root.join("link.rrd")).unwrap(),
        alias.clone(),
    );
    assert_eq!(
        handler
            .resolve_data_sources(&[file])
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
    let mut prefix = DataSource::new_rrd_url(url::Url::from_directory_path(&root).unwrap(), alias);
    prefix.is_prefix = true;
    assert_eq!(
        handler
            .resolve_data_sources(&[prefix])
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
}

/// Datasets created before asset datasets were introduced don't have one. Querying assets on
/// such a dataset returns no assets, and updating its entry creates the missing asset dataset.
#[tokio::test]
async fn legacy_dataset_without_asset_dataset() {
    let handler = build_handler();

    let dataset_id = EntryId::new();
    handler
        .store
        .write()
        .await
        .create_dataset_impl(
            EntryName::new("legacy_dataset").unwrap(),
            dataset_id,
            DatasetKind::Recording,
            None,
        )
        .unwrap();

    let responses: Vec<_> = handler
        .get_assets_for_segment(
            tonic::Request::new(GetAssetsForSegmentRequest::default()).with_entry_id(dataset_id),
        )
        .await
        .expect("querying assets should succeed without an asset dataset")
        .into_inner()
        .try_collect()
        .await
        .unwrap();
    assert!(
        responses.is_empty(),
        "a dataset without an asset dataset should have no assets"
    );

    let updated: ext::DatasetEntry = handler
        .update_dataset_entry(
            tonic::Request::new(
                UpdateDatasetEntryRequest {
                    id: dataset_id,
                    dataset_details: Default::default(),
                }
                .into(),
            )
            .with_entry_id(dataset_id),
        )
        .await
        .expect("updating the entry should succeed")
        .into_inner()
        .dataset
        .unwrap()
        .try_into()
        .unwrap();

    let asset_dataset_id = updated
        .dataset_details
        .asset_dataset
        .expect("updating the entry should create the missing asset dataset");
    let store = handler.store.read().await;
    assert_eq!(
        store.dataset(asset_dataset_id).unwrap().dataset_kind(),
        DatasetKind::Asset,
    );
}
