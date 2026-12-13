use std::sync::Arc;

use egui_webview::WebViewEvent;
use egui_webview::url::{Host, ParseError, Url};
use re_sdk_types::blueprint::archetypes::WebViewContent;
use re_sdk_types::components::Text;
use re_sdk_types::{View as _, ViewClassIdentifier};
use re_ui::Help;
use re_viewer_context::{
    SystemCommand, SystemCommandSender as _, ViewClass, ViewClassRegistryError, ViewQuery,
    ViewSpawnHeuristics, ViewState, ViewSystemExecutionError, ViewerContext,
};
use re_viewport_blueprint::ViewProperty;

/// A view that shows a web page, loaded from a URL or given as raw HTML in the blueprint.
#[derive(Default)]
pub struct WebView;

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
        _state: &mut dyn ViewState,
        query: &ViewQuery<'_>,
        _system_output: re_viewer_context::SystemExecutionOutput,
    ) -> Result<re_viewer_context::ViewClassUiOutput, ViewSystemExecutionError> {
        re_tracing::profile_function!();

        // Rerun asks for Chromium in its own way, so `WebView` never shows its own install UI.
        let showing_cef_install_ui = match crate::web_backend() {
            crate::WebBackendKind::Cef => crate::cef_install_ui(ui),
            crate::WebBackendKind::IFrame | crate::WebBackendKind::System => false,
        };
        if showing_cef_install_ui {
            return Ok(Default::default());
        }

        let content = ViewProperty::from_archetype_for_view::<WebViewContent>(ctx, query.view_id);
        let non_empty = |component| -> Result<Option<Text>, ViewSystemExecutionError> {
            Ok(content
                .component_or_empty::<Text>(component)?
                .filter(|text| !text.as_str().is_empty()))
        };

        let url = non_empty(WebViewContent::descriptor_url().component)?;
        let html = non_empty(WebViewContent::descriptor_html().component)?;
        if url.is_none() && html.is_none() {
            ui.centered_and_justified(|ui| {
                ui.weak("No page. Set the URL or HTML of this view in the selection panel.");
            });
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

        // A page is closed in the first frame in which its view isn't shown, such as when its
        // tab isn't selected. Showing it again loads it from scratch.
        let webview = egui_webview::WebView::new(egui::Id::unique(("re_view_web", query.view_id)));

        let (response, shown_url) = if let Some(url) = url {
            let parsed =
                parse_url(url.as_str()).map_err(|err| ViewSystemExecutionError::InvalidUrl {
                    err: Arc::new(err),
                    url: url.as_str().to_owned(),
                })?;
            (webview.url(&parsed).show(ui), Some(parsed))
        } else if let Some(html) = html {
            (webview.html(html.as_str()).show(ui), None)
        } else {
            return Ok(Default::default());
        };

        let mut loading = None;
        for event in response.events {
            if let WebViewEvent::Loading { url } = &event {
                loading = Some(url.clone());
            }
            handle_event(ui.ctx(), event);
        }

        // When the user follows a link, the blueprint follows the page.
        if let Some(shown_url) = &shown_url
            && let Some(loading) = loading
            && &loading != shown_url
            && is_web_url(&loading)
        {
            content.save_blueprint_component(
                ctx,
                &WebViewContent::descriptor_url(),
                &Text::from(loading.as_str()),
            );
        }

        Ok(Default::default())
    }
}

/// Acts on what happened in a page since the last frame.
fn handle_event(egui_ctx: &egui::Context, event: WebViewEvent) {
    match event {
        WebViewEvent::Loading { url } => re_log::debug!(%url, "Web view: loading page"),
        WebViewEvent::Loaded { url } => re_log::debug!(%url, "Web view: loaded page"),
        WebViewEvent::LoadFailed { url, error } => {
            re_log::warn!(%url, "Web view: failed to load page: {error}");
        }
        WebViewEvent::Crashed { error } => {
            re_log::warn!("Web view: the page crashed: {error}");
        }
        // The page asked for a new tab, such as with a `target="_blank"` link.
        // The view has only one page, so the system browser opens it.
        WebViewEvent::NewWindowRequested { url, user_gesture } => {
            if !is_web_url(&url) {
                re_log::info!(%url, "Web view: blocked a page from opening a non-web URL");
            } else if user_gesture {
                re_log::debug!(%url, "Web view: opening a new tab in the browser");
                egui_ctx.open_url(egui::OpenUrl::new_tab(url));
            } else {
                // Without a click, this is usually an unwanted popup.
                re_log::info!(%url, "Web view: blocked a page from opening a new window");
            }
        }
        WebViewEvent::Message(message) => {
            re_log::debug!("Web view: the page sent a message: {message:?}");
        }
        WebViewEvent::CommandFailed { command, error } => {
            re_log::warn!("Web view: {command:?} failed: {error}");
        }
        // TODO(rerun-io/egui_crates#263): remove this arm.
        event => re_log::debug!("Web view: {event:?}"),
    }
}

/// Whether `url` is `http` or `https`, the only URLs a web view loads, saves, or opens.
///
/// On the web, a `javascript:` URL would run with the viewer's origin.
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
    use super::{UrlError, parse_url};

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
}
