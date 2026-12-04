#![cfg(target_arch = "wasm32")]

use re_protos::cloud::v1alpha1::VersionRequest;
use re_protos::cloud::v1alpha1::rerun_cloud_service_client::RerunCloudServiceClient;
use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

fn redap_port() -> u16 {
    web_sys::window()
        .expect("test should run in a browser window")
        .location()
        .port()
        .expect("window location port should be available")
        .parse()
        .expect("window location port should be valid")
}

#[wasm_bindgen_test]
async fn check_native_redap_server_version_endpoint() {
    re_log::setup_logging();

    let origin = re_uri::Origin::http_local_host(redap_port());
    let channel = re_redap_client::channel(origin)
        .await
        .expect("failed to create gRPC channel");
    let response = RerunCloudServiceClient::new(channel)
        .version(VersionRequest {})
        .await
        .expect("failed to call gRPC Version")
        .into_inner();

    let build_info = response
        .build_info
        .expect("server should report build info");
    assert_eq!(build_info.crate_name.as_deref(), Some("re_web_tests"));
}
