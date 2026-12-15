use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use egui_webview::url::{Host, ParseError, Url};
use egui_webview::{WebViewEvent, WebViewSource};
use re_log_channel::UiCallback;
use re_sdk_types::blueprint::archetypes::WebViewContent;
use re_sdk_types::components::Text;
use re_sdk_types::{View as _, ViewClassIdentifier};
use re_ui::Help;
use re_viewer_context::{
    SystemCommand, SystemCommandSender as _, ViewClass, ViewClassRegistryError, ViewClassUiOutput,
    ViewId, ViewQuery, ViewSpawnHeuristics, ViewState, ViewStateExt as _, ViewSystemExecutionError,
    ViewerContext, ViewerDiagnostic, ViewerEventSubscription, ViewerReportSeverity,
};
use re_viewport_blueprint::ViewProperty;

use crate::bridge;

/// A view that shows a web page, loaded from a URL or given as raw HTML in the blueprint.
#[derive(Default)]
pub struct WebView;

#[derive(Default)]
struct WebViewState {
    /// The page from the blueprint's HTML, with the client before it.
    ///
    /// Kept so that we only build it again when the HTML changes.
    html_page: Option<HtmlPage>,

    /// True once the viewer receives `rerun:connect` from this document.
    /// Loading the page alone does not enable control requests.
    connected: bool,

    /// All listeners in the current document share one subscription.
    /// Drop the handle on unsubscribe or disconnect so a new document starts without listeners.
    subscription: Option<ViewerEventSubscription>,

    /// A failure persists until reload; an unknown-event warning lasts until the next event.
    page_report: Option<ViewerDiagnostic>,

    /// Changes when a page loads or the bridge reconnects.
    ///
    /// The widget keeps its ID across reloads, but the new document can reuse a request ID
    /// while the old request is still running. A callback must only send its reply if the
    /// generation still matches the one it captured for that request.
    bridge_generation: Arc<AtomicU64>,

    /// The event callback can run before the view draws and cannot borrow the view state.
    /// It shares this frame number with the UI to detect when the page has closed.
    shown_in_frame: Option<Arc<AtomicU64>>,
}

struct HtmlPage {
    html: String,
    source: WebViewSource,
}

impl WebViewState {
    /// Returns the raw IPC text for a `Message` event so the caller can handle the bridge protocol.
    /// All other events return `None`; they may update the connection or the view's diagnostics.
    fn page_event(&mut self, ctx: &egui::Context, event: WebViewEvent) -> Option<String> {
        if self
            .page_report
            .as_ref()
            .is_some_and(|report| report.severity == ViewerReportSeverity::Warning)
        {
            self.page_report = None;
        }
        let (summary, details) = match event {
            WebViewEvent::Loading { .. } => {
                self.invalidate_connection();
                self.page_report = None;
                return None;
            }
            WebViewEvent::Loaded { .. } => {
                self.page_report = None;
                return None;
            }
            WebViewEvent::LoadFailed { error, .. } => {
                ("Web view failed to load the page", error.to_string())
            }
            WebViewEvent::Crashed { error } => ("Web view process crashed", error.to_string()),
            WebViewEvent::Message(message) => return Some(message),
            WebViewEvent::NewWindowRequested { url, user_gesture } => {
                if user_gesture && is_web_url(&url) {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
                return None;
            }
            WebViewEvent::CommandFailed { command, error } => {
                re_log::warn!("Web view: {command:?} failed: {error}");
                return None;
            }
            _ => {
                self.page_report.get_or_insert_with(|| ViewerDiagnostic {
                    severity: ViewerReportSeverity::Warning,
                    summary: "Ignoring an unknown web view event".to_owned(),
                    details: None,
                });
                return None;
            }
        };
        self.invalidate_connection();
        self.page_report = Some(ViewerDiagnostic {
            severity: ViewerReportSeverity::Error,
            summary: summary.to_owned(),
            details: Some(details),
        });
        None
    }

    /// Disconnects the bridge and invalidates replies to outstanding requests.
    fn invalidate_connection(&mut self) {
        self.connected = false;
        self.subscription = None;
        self.bridge_generation.fetch_add(1, Ordering::Relaxed);
    }
}

impl ViewState for WebViewState {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn heap_size_bytes(&self) -> u64 {
        use re_byte_size::SizeBytes as _;

        self.page_report.heap_size_bytes()
            + self.html_page.as_ref().map_or(0, |page| {
                page.html.heap_size_bytes() + page.source.html().map_or(0, |html| html.len() as u64)
            })
    }
}

type ViewType = re_sdk_types::blueprint::views::WebView;

/// Why [`parse_url`] rejected a URL.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
enum UrlError {
    #[error(transparent)]
    Parse(#[from] ParseError),

    #[error("only http and https URLs can be shown, not {scheme:?}")]
    UnsupportedScheme { scheme: String },
}

impl ViewClass for WebView {
    fn identifier() -> ViewClassIdentifier {
        ViewType::identifier()
    }

    fn display_name(&self) -> &'static str {
        "Web"
    }

    fn icon(&self) -> &'static re_ui::Icon {
        &re_ui::icons::VIEW_WEB
    }

    fn help(&self, _os: egui::os::OperatingSystem) -> Help {
        Help::new("Web view")
            .markdown("Shows a web page, loaded from a URL or given as raw HTML in the blueprint.")
    }

    fn on_register(
        &self,
        _system_registry: &mut re_viewer_context::ViewSystemRegistrator<'_>,
    ) -> Result<(), ViewClassRegistryError> {
        Ok(())
    }

    fn new_state(&self) -> Box<dyn ViewState> {
        Box::<WebViewState>::default()
    }

    fn layout_priority(&self) -> re_viewer_context::ViewClassLayoutPriority {
        re_viewer_context::ViewClassLayoutPriority::Low
    }

    fn spawn_heuristics(
        &self,
        _ctx: &ViewerContext<'_>,
        _spawn_context: re_viewer_context::ViewSpawnContext,
    ) -> ViewSpawnHeuristics {
        ViewSpawnHeuristics::empty()
    }

    fn ui(
        &self,
        ctx: &ViewerContext<'_>,
        _missing_chunk_reporter: &re_viewer_context::MissingChunkReporter,
        ui: &mut egui::Ui,
        state: &mut dyn ViewState,
        query: &ViewQuery<'_>,
        _system_output: re_viewer_context::SystemExecutionOutput,
    ) -> Result<ViewClassUiOutput, ViewSystemExecutionError> {
        re_tracing::profile_function!();

        let content = ViewProperty::from_archetype_for_view::<WebViewContent>(ctx, query.view_id);
        let non_empty = |component| -> Result<Option<Text>, ViewSystemExecutionError> {
            Ok(content
                .component_or_empty::<Text>(component)?
                .filter(|text| !text.as_str().is_empty()))
        };

        let state = state.downcast_mut::<WebViewState>()?;
        let url = non_empty(WebViewContent::descriptor_url().component)?;
        let html = non_empty(WebViewContent::descriptor_html().component)?;
        let parsed = if let Some(url) = &url {
            Some(match parse_url(url.as_str()) {
                Ok(parsed) => parsed,
                Err(err) => {
                    state.page_report = None;
                    return Ok(ViewClassUiOutput::default().with_report(ViewerDiagnostic {
                        severity: ViewerReportSeverity::Error,
                        summary: "Invalid web view URL".to_owned(),
                        details: Some(err.to_string()),
                    }));
                }
            })
        } else {
            None
        };
        if parsed.is_none() && html.is_none() {
            state.page_report = None;
            show_missing(ui);
            return Ok(Default::default());
        }

        let blueprint = ctx.blueprint_db();
        if !ctx
            .app_ctx
            .trusted_blueprints
            .contains(blueprint.store_id())
        {
            // The active blueprint is a clone without data sources, so show those of the
            // blueprint it was cloned from.
            let sources: Vec<String> = blueprint
                .cloned_from()
                .and_then(|source_id| ctx.store_bundle().get(source_id))
                .unwrap_or(blueprint)
                .data_sources()
                .iter()
                .map(ToString::to_string)
                .collect();
            if crate::trust_ui::trust_ui(ui, url.as_ref().map(Text::as_str), &sources) {
                ctx.command_sender()
                    .send_system(SystemCommand::TrustBlueprint(blueprint.store_id().clone()));
            }
            return Ok(Default::default());
        }

        // Rerun asks for Chromium in its own way, so `WebView` never shows its own install UI.
        let showing_cef_install_ui = match crate::web_backend() {
            crate::WebBackendKind::Cef => crate::cef_install_ui(ui),
            crate::WebBackendKind::IFrame | crate::WebBackendKind::System => false,
        };
        if showing_cef_install_ui {
            return Ok(Default::default());
        }

        if let Some(parsed) = parsed {
            if let Some(loading) = show_url(ui, query.view_id, state, &parsed)
                && loading != parsed
                && is_web_url(&loading)
            {
                content.save_blueprint_component(
                    ctx,
                    &WebViewContent::descriptor_url(),
                    &Text::from(loading.as_str()),
                );
            }
        } else if let Some(html) = html {
            show_html(ctx, ui, query.view_id, state, html.as_str());
        }
        Ok(ViewClassUiOutput {
            reports: state.page_report.iter().cloned().collect(),
        })
    }
}

fn show_url(
    ui: &mut egui::Ui,
    view_id: ViewId,
    state: &mut WebViewState,
    url: &Url,
) -> Option<Url> {
    if state.shown_in_frame.take().is_some() {
        state.invalidate_connection();
        state.page_report = None;
    }
    // URL pages are display-only. Keep their widget ID separate so that a queued HTML
    // reply cannot execute in a URL page after a blueprint change.
    let response = egui_webview::WebView::new(egui::Id::unique(("re_view_web_url", view_id)))
        .url(url)
        .show(ui);
    let mut loading = None;
    for event in response.events {
        if let WebViewEvent::Loading { url } = &event {
            loading = Some(url.clone());
        }
        state.page_event(ui.ctx(), event);
    }
    loading
}

fn show_html(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    view_id: ViewId,
    state: &mut WebViewState,
    html: &str,
) {
    // A page is closed in the first frame in which its view isn't shown, such as when its
    // tab isn't selected. Showing it again loads it from scratch.
    let frame = ctx.egui_ctx().cumulative_frame_nr();
    if state
        .shown_in_frame
        .as_ref()
        .is_none_or(|shown| shown.load(Ordering::Relaxed) + 1 < frame)
    {
        state.page_report = None;
        state.invalidate_connection();
    }
    let shown = state.shown_in_frame.get_or_insert_with(Default::default);
    shown.store(frame, Ordering::Relaxed);
    let shown = Arc::clone(shown);

    // The document owns the JS connection, so its lifetime must match the per-recording view state.
    let page_id = egui::Id::unique(("re_view_web", ctx.store_id(), view_id));
    let response = egui_webview::WebView::new(page_id)
        .source(html_page(state, html))
        .show(ui);

    for event in response.events {
        let Some(message) = state.page_event(ui.ctx(), event) else {
            continue;
        };
        match message.as_str() {
            "rerun:connect" => {
                state.invalidate_connection();
                state.connected = true;
                send(
                    ctx.egui_ctx(),
                    page_id,
                    &serde_json::json!({"id": 0, "result": view_id.uuid().to_string()}).to_string(),
                );
                continue;
            }
            _ if !state.connected => continue,
            "rerun:subscribe" => {
                state.subscription.get_or_insert_with(|| {
                    let egui_ctx = ctx.egui_ctx().clone();
                    let shown = Arc::clone(&shown);
                    ctx.app_ctx.viewer_events.subscribe(move |event| {
                        use re_log::ResultExt as _;

                        // Events can precede this frame's UI. After a full frame without
                        // the view, egui_webview has closed its page but the view state persists.
                        if shown.load(Ordering::Relaxed) + 1 < egui_ctx.cumulative_frame_nr() {
                            return;
                        }
                        if let Some(json) = serde_json::to_string(event).ok_or_log_error() {
                            send(&egui_ctx, page_id, &format!(r#"{{"event":{json}}}"#));
                        }
                    })
                });
                continue;
            }
            "rerun:unsubscribe" => {
                state.subscription = None;
                continue;
            }
            _ => {}
        }
        let Some((id, request)) = bridge::request(&message) else {
            continue;
        };
        let request = match request {
            Ok(request) => request,
            Err(err) => {
                send(ctx.egui_ctx(), page_id, &bridge::reply(id, Err(err)));
                continue;
            }
        };
        let egui_ctx = ctx.egui_ctx().clone();
        let bridge_generation = Arc::clone(&state.bridge_generation);
        let request_generation = bridge_generation.load(Ordering::Relaxed);
        let on_done = UiCallback::new(move |result| {
            if request_generation == bridge_generation.load(Ordering::Relaxed) {
                send(&egui_ctx, page_id, &bridge::reply(id, result));
                egui_ctx.request_repaint();
            }
        });
        ctx.command_sender()
            .send_system(SystemCommand::ViewerControl { request, on_done });
    }
}

fn show_missing(ui: &mut egui::Ui) {
    ui.centered_and_justified(|ui| {
        ui.weak("No page. Set the URL or HTML of this view in the selection panel.");
    });
}

/// The page for `html`, built again only when the HTML changed.
fn html_page<'a>(state: &'a mut WebViewState, html: &str) -> &'a WebViewSource {
    if state
        .html_page
        .as_ref()
        .is_some_and(|page| page.html != html)
    {
        state.html_page = None;
    }
    &state
        .html_page
        .get_or_insert_with(|| HtmlPage {
            html: html.to_owned(),
            source: WebViewSource::Html(with_prelude(bridge::CLIENT_JS, html)),
        })
        .source
}

fn send(ctx: &egui::Context, page_id: egui::Id, json: &str) {
    // TODO(andreas): Before enabling URL pages, design a data-only reply path with verified
    // endpoints. egui_webview's HTML prelude executes arbitrary scripts from its parent;
    // copying that receiver into an external page would grant its embedder code execution.
    egui_webview::WebView::evaluate_script(
        ctx,
        page_id,
        format!("window.dispatchEvent(new CustomEvent('rerun:reply', {{detail:{json}}}));"),
    );
}

/// Inserts the client before page scripts, but after the doctype to preserve standards mode.
fn with_prelude(client: &str, html: &str) -> String {
    let body = html.trim_start();
    let doctype_len = if body
        .get(..9)
        .is_some_and(|start| start.eq_ignore_ascii_case("<!doctype"))
    {
        body.find('>').map_or(0, |end| end + 1)
    } else {
        0
    };
    let (doctype, rest) = body.split_at(doctype_len);
    format!("{doctype}<script>{client}</script>{rest}")
}

fn is_web_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Parses a URL typed by a user.
///
/// Only [web URLs](is_web_url) are allowed.
///
/// A URL without a scheme gets `https://`, or `http://` if its host is this machine, where
/// servers rarely have a certificate.
fn parse_url(url: &str) -> Result<Url, UrlError> {
    let url = url.trim();
    let parsed = match Url::parse(url) {
        Ok(parsed) if !starts_with_host_and_port(url) => parsed,
        Ok(_) | Err(ParseError::RelativeUrlWithoutBase) => {
            let https = Url::parse(&format!("https://{url}"))?;
            if is_loopback(&https) {
                Url::parse(&format!("http://{url}"))?
            } else {
                https
            }
        }
        Err(err) => return Err(err.into()),
    };
    if is_web_url(&parsed) {
        Ok(parsed)
    } else {
        Err(UrlError::UnsupportedScheme {
            scheme: parsed.scheme().to_owned(),
        })
    }
}

/// Whether `url` starts with a host and a port, like `localhost:8080/path`.
///
/// Such a URL parses, but with the host as its scheme.
fn starts_with_host_and_port(url: &str) -> bool {
    url.split_once(':')
        .and_then(|(_host, rest)| rest.split(['/', '?', '#']).next())
        .is_some_and(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Whether the host of `url` is this machine.
fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn page_failure_survives_messages_until_reload() {
        use super::{ViewerReportSeverity, WebViewEvent, WebViewState};

        let url = super::Url::parse("about:blank").unwrap();
        for (event, details) in [
            (
                WebViewEvent::Crashed {
                    error: egui_webview::PageCrashError {
                        kind: egui_webview::PageCrashKind::AbnormalExit,
                        message: "process exited".to_owned(),
                    },
                },
                "process exited",
            ),
            (
                WebViewEvent::LoadFailed {
                    url: url.clone(),
                    error: egui_webview::PageLoadError {
                        kind: egui_webview::PageLoadErrorKind::Other,
                        message: "load failed".to_owned(),
                    },
                },
                "load failed",
            ),
        ] {
            let mut state = WebViewState::default();
            let ctx = egui::Context::default();
            state.page_event(&ctx, event);
            state.page_event(&ctx, WebViewEvent::Message("rerun:connect".to_owned()));
            let report = state.page_report.as_ref().expect("expected a page failure");
            assert_eq!(report.severity, ViewerReportSeverity::Error);
            assert!(
                report
                    .details
                    .as_deref()
                    .is_some_and(|text| text.contains(details))
            );

            state.page_event(&ctx, WebViewEvent::Loading { url: url.clone() });
            assert!(state.page_report.is_none());
        }
    }

    #[test]
    fn loading_a_new_document_drops_the_subscription() {
        let events = re_viewer_context::ViewerEvents::default();
        let mut state = super::WebViewState {
            subscription: Some(events.subscribe(|_| {})),
            ..Default::default()
        };
        let url = super::Url::parse("about:blank").unwrap();
        state.page_event(
            &egui::Context::default(),
            super::WebViewEvent::Loading { url },
        );
        assert!(state.subscription.is_none());
    }

    use super::{UrlError, parse_url, with_prelude};

    fn parsed(url: &str) -> Result<String, UrlError> {
        parse_url(url).map(|url| url.to_string())
    }

    #[test]
    fn url_without_scheme_gets_one() {
        assert_eq!(
            parsed(" www.egui.rs "),
            Ok("https://www.egui.rs/".to_owned())
        );
        assert_eq!(
            parsed("egui.rs/path?q=1"),
            Ok("https://egui.rs/path?q=1".to_owned())
        );
        assert_eq!(
            parsed("egui.rs:8080/path"),
            Ok("https://egui.rs:8080/path".to_owned())
        );
        assert_eq!(parsed("http://egui.rs"), Ok("http://egui.rs/".to_owned()));
    }

    #[test]
    fn local_host_without_scheme_gets_http() {
        assert_eq!(
            parsed("localhost:8080"),
            Ok("http://localhost:8080/".to_owned())
        );
        assert_eq!(
            parsed("localhost:443/path"),
            Ok("http://localhost:443/path".to_owned())
        );
        assert_eq!(
            parsed("127.0.0.1:8000"),
            Ok("http://127.0.0.1:8000/".to_owned())
        );
        assert_eq!(parsed("[::1]:8000"), Ok("http://[::1]:8000/".to_owned()));
        assert_eq!(
            parsed("https://localhost:8080"),
            Ok("https://localhost:8080/".to_owned())
        );
    }

    #[test]
    fn only_http_and_https_are_allowed() {
        for (url, scheme) in [
            ("javascript:alert(1)", "javascript"),
            ("data:text/html,<script>alert(1)</script>", "data"),
            ("file:///etc/passwd", "file"),
            ("about:blank", "about"),
            ("mailto:someone@example.com", "mailto"),
        ] {
            assert_eq!(
                parsed(url),
                Err(UrlError::UnsupportedScheme {
                    scheme: scheme.to_owned()
                }),
                "{url:?} must be rejected"
            );
        }
        assert!(parsed("").is_err(), "an empty URL must be rejected");
    }

    #[test]
    fn prelude_goes_after_doctype() {
        let prelude = "<script>Y</script>";
        assert_eq!(
            with_prelude("Y", "\n<!DOCTYPE html><p>hi</p>"),
            format!("<!DOCTYPE html>{prelude}<p>hi</p>")
        );
        assert_eq!(
            with_prelude("Y", "<p>hi</p>"),
            format!("{prelude}<p>hi</p>")
        );
        assert_eq!(with_prelude("Y", "<!doc"), format!("{prelude}<!doc"));
        assert_eq!(
            with_prelude("Y", "<!doctype"),
            format!("{prelude}<!doctype")
        );
    }
}
