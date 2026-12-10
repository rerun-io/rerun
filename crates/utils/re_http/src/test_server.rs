//! A local HTTP server for the tests of this crate.

#![expect(clippy::unwrap_used)] // tests

/// Serves `response` to the first request, and returns the URL to request.
pub fn serve_once(response: tiny_http::Response<std::io::Cursor<Vec<u8>>>) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.server_addr().to_ip().unwrap());
    std::thread::Builder::new()
        .name("test_http_server".to_owned())
        .spawn(move || {
            server.recv().unwrap().respond(response).unwrap();
        })
        .unwrap();
    url
}
