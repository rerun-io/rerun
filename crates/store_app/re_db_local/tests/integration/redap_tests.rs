#![cfg(feature = "lance")]

use re_db_local::{RerunCloudHandler, RerunCloudHandlerBuilder};

// The lint fires locally but not on CI, so we use `allow` instead of `expect`:
#[allow(clippy::unused_async, clippy::allow_attributes)] // needed by the macro
async fn build() -> RerunCloudHandler {
    RerunCloudHandlerBuilder::new_temporary(re_build_info::cargo_build_info!())
        .build()
        .expect("failed to build handler")
}

re_redap_tests::generate_redap_tests!(build);
re_redap_tests::generate_oss_only_redap_tests!(build);

#[tokio::test(flavor = "multi_thread")]
async fn version() {
    let build_info = re_build_info::cargo_build_info!();
    let handle = re_db_local::Args {
        temporary: true,
        host: std::net::Ipv4Addr::LOCALHOST.into(),
        port: 0,
        ..Default::default()
    }
    .create_server_handle(build_info.clone())
    .await
    .expect("failed to start server");

    let addr = handle.connect_addr();
    let response = re_http::fetch(re_http::client().get(format!("http://{addr}/version")))
        .await
        .expect("failed to get `/version`");
    let text = response.text();
    if !response.is_success() {
        eprintln!(
            "failed to get `/version`, error: {} {text:?}",
            response.status
        );
        handle.shutdown_and_wait().await;
        panic!();
    }

    assert_eq!(text, Some(build_info.to_string().as_str()));

    handle.shutdown_and_wait().await;
}
