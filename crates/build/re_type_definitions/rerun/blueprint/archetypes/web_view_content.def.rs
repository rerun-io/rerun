// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// What a web view shows.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rerun(state = "unstable")]
pub struct WebViewContent {
    /// The URL of the page to load.
    ///
    /// Takes precedence over `html`. URL pages are display-only and do not receive the viewer bridge.
    #[rerun(optional)]
    pub url: Option<rerun::components::Text>,

    /// The page, as raw HTML.
    ///
    /// The viewer sets `window.WebViewerClient` before page scripts run.
    /// Call `const client = await WebViewerClient.connect()` to connect to the hosting view.
    /// `client.view.viewId` is its UUID. `client.view.latestAt(…)` reads recording data with
    /// that view's blueprint settings. The client also exposes all viewer control operations.
    ///
    /// **Only supply HTML you trust to control the viewer and read its recording data.**
    ///
    /// On the web, the page and any document it navigates to run in a sandboxed `<iframe>`
    /// with an opaque origin. Navigation does not guarantee that the new document loses
    /// viewer control or that pending replies are discarded.
    #[rerun(optional)]
    pub html: Option<rerun::components::Text>,
}
