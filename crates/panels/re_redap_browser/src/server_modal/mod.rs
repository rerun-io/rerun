use std::str::FromStr as _;

use egui::{Direction, Layout, OpenUrl, RichText};
use egui_extras::{Size, StripBuilder};
use re_auth::Jwt;
use re_redap_client::ConnectionRegistryHandle;
use re_ui::modal::{ModalHandler, ModalWrapper};
use re_ui::text_edit::TextEditExt as _;
use re_ui::{ButtonExt as _, UiExt as _};
use re_uri::Scheme;
use re_viewer_context::{
    AppContext, EditRedapServerModalCommand, Route, SystemCommand, SystemCommandSender as _,
};

use crate::context::Context;
use crate::servers::{AddServerCommand, Command, ServerLifetime};

mod login_flow;
pub use login_flow::{LoginError, LoginFlow, LoginFlowResult};

/// Should the modal edit an existing server or add a new one?
pub enum ServerModalMode {
    /// Show an empty modal to add a new server.
    Add,

    /// Show a modal to edit an existing server.
    ///
    /// You should ensure that the [`re_uri::Origin`] exists. (Otherwise, this leads to bad UX,
    /// since the modal will be titled "Edit server" but for the user it's a new server.)
    Edit(EditRedapServerModalCommand),
}

enum AuthKind {
    None,
    Token(String),
    RerunAccount(Option<Box<LoginFlow>>),
}

/// Authentication state for the server modal.
struct Authentication {
    kind: AuthKind,
    error: Option<LoginError>,
}

impl Authentication {
    /// Initialize auth state.
    ///
    /// This attempts to load credentials from disk if `use_stored_credentials`
    /// is set to `true`. Note that they are accepted even if they are expired,
    /// the assumption being that they'll be refreshed automatically before usage.
    ///
    /// Optionally, this can be given a token, which takes
    /// precedence over stored credentials.
    fn new(kind: AuthKind) -> Self {
        Self { kind, error: None }
    }

    /// This cleans up the login flow's resources, such as
    /// closing popup windows.
    fn reset_login_flow(&mut self) {
        if let AuthKind::RerunAccount(flow) = &mut self.kind {
            *flow = None;
        }
    }

    /// `signed_in_url` is only used on web as the `OAuth` redirect URI.
    fn start_login_flow(&mut self, ui: &egui::Ui, signed_in_url: Option<&url::Url>) {
        let result = LoginFlow::open(ui.ctx(), signed_in_url);
        match result {
            Ok(flow) => {
                self.kind = AuthKind::RerunAccount(Some(Box::new(flow)));
            }
            Err(err) => {
                self.error = Some(err);
            }
        }
    }
}

pub struct ServerModal {
    modal: ModalHandler,

    mode: ServerModalMode,
    scheme: Scheme,

    /// What the user typed in the host field: a host, or a pasted URL that is yet to be split
    /// into scheme, host, and port.
    host_text: String,

    auth: Authentication,
    port: u16,
}

impl Default for ServerModal {
    fn default() -> Self {
        Self {
            modal: Default::default(),
            mode: ServerModalMode::Add,
            scheme: Scheme::RerunHttps,
            host_text: String::new(),
            auth: Authentication::new(AuthKind::RerunAccount(None)),
            port: 443,
        }
    }
}

impl ServerModal {
    pub fn open(
        &mut self,
        mode: ServerModalMode,
        connection_registry: &ConnectionRegistryHandle,
        login_enabled: bool,
    ) {
        let default_auth_kind = if login_enabled {
            AuthKind::RerunAccount(None)
        } else {
            AuthKind::None
        };

        *self = match mode {
            ServerModalMode::Add => {
                let auth = Authentication::new(default_auth_kind);

                Self {
                    mode: ServerModalMode::Add,
                    auth,
                    ..Default::default()
                }
            }
            ServerModalMode::Edit(edit) => {
                let re_uri::Origin { scheme, host, port } = edit.origin.clone();

                let credentials = connection_registry.credentials(&edit.origin);
                let auth = match credentials {
                    Some(re_redap_client::Credentials::Token(token)) => {
                        Authentication::new(AuthKind::Token(token.as_str().to_owned()))
                    }
                    Some(re_redap_client::Credentials::Stored) if login_enabled => {
                        Authentication::new(AuthKind::RerunAccount(None))
                    }
                    Some(re_redap_client::Credentials::Stored) | None => {
                        Authentication::new(AuthKind::None)
                    }
                };

                Self {
                    modal: Default::default(),
                    mode: ServerModalMode::Edit(edit),
                    scheme,
                    host_text: host.to_string(),
                    auth,
                    port,
                }
            }
        };

        self.modal.open();
    }

    pub fn logout(&mut self) {
        self.auth.reset_login_flow();
    }

    pub fn ui(
        &mut self,
        app_ctx: &AppContext<'_>,
        ctx: &Context<'_>,
        ui: &egui::Ui,
        has_remote_server: bool,
    ) {
        let was_open = self.modal.is_open();

        self.modal.ui(
            ui.ctx(),
            || {
                let title = match &self.mode {
                    ServerModalMode::Add => "Connect to Rerun DB".to_owned(),
                    ServerModalMode::Edit(edit) => {
                        if let Some(title) = &edit.title {
                            title.clone()
                        } else {
                            format!("Edit server: {}", edit.origin.host)
                        }
                    }
                };
                ModalWrapper::new(&title)
                    .default_height(300.0)
                    .min_height(300.0)
            },
            |ui| {
                let label = ui.label("Address");

                egui::Sides::new()
                    .shrink_left()
                    .height(re_ui::Size::inherited(ui).height())
                    .show(
                        ui,
                        |ui| {
                            egui::ComboBox::new("scheme", "")
                                .selected_text(if self.scheme == Scheme::RerunHttp {
                                    "http"
                                } else {
                                    "https"
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.scheme,
                                        Scheme::RerunHttps,
                                        "https",
                                    );
                                    ui.selectable_value(
                                        &mut self.scheme,
                                        Scheme::RerunHttp,
                                        "http",
                                    );
                                });

                            ui.scope(|ui| {
                                let host_is_invalid = url::Host::parse(&self.host_text).is_err();
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.host_text)
                                        .lock_focus(false)
                                        .hint_text("Host name")
                                        .desired_width(ui.available_width())
                                        .invalid(host_is_invalid),
                                )
                                .labelled_by(label.id);
                                self.host_text = self.host_text.trim().to_owned();
                            });
                        },
                        |ui| {
                            ui.add(egui::DragValue::new(&mut self.port));
                        },
                    );

                let mut host = url::Host::parse(&self.host_text);
                if host.is_err()
                    && let Ok(url) = url::Url::parse(&self.host_text)
                {
                    // Maybe the user pasted a full URL, with scheme and port?
                    // Then handle that gracefully! `from_str` requires the url
                    // with the "://" part so we just pass the whole url.
                    match url.scheme() {
                        "https" => self.scheme = Scheme::RerunHttps,
                        "http" => self.scheme = Scheme::RerunHttp,
                        _ => {
                            if let Ok(scheme) = Scheme::from_str(&self.host_text) {
                                self.scheme = scheme;
                            }
                        }
                    }

                    if let Some(url_host) = url.host_str() {
                        self.host_text = url_host.to_owned();
                        host = url::Host::parse(&self.host_text);
                    }

                    if let Some(port) = url.port() {
                        self.port = port;
                    }
                }

                ui.add_space(14.0);

                ui.label("Authentication");

                let login_enabled = app_ctx.login_enabled;
                ui.selectable_toggle(|ui| {
                    let num_options = if login_enabled { 3 } else { 2 };
                    StripBuilder::new(ui)
                        .sizes(Size::relative(1.0 / num_options as f32), num_options)
                        .cell_layout(Layout::centered_and_justified(Direction::TopDown))
                        .horizontal(|mut strip| {
                            if login_enabled {
                                strip.cell(|ui| {
                                    if ui
                                        .selectable_label(
                                            matches!(self.auth.kind, AuthKind::RerunAccount(_)),
                                            "Account login",
                                        )
                                        .clicked()
                                    {
                                        self.auth.kind = AuthKind::RerunAccount(None);
                                        self.auth.error = None;
                                    }
                                });
                            }

                            strip.cell(|ui| {
                                if ui
                                    .selectable_label(
                                        matches!(self.auth.kind, AuthKind::Token(_)),
                                        "Access token",
                                    )
                                    .clicked()
                                {
                                    self.auth.kind = AuthKind::Token(String::new());
                                    self.auth.error = None;
                                }
                            });

                            strip.cell(|ui| {
                                if ui
                                    .selectable_label(
                                        matches!(self.auth.kind, AuthKind::None),
                                        "No authentication",
                                    )
                                    .clicked()
                                {
                                    self.auth.kind = AuthKind::None;
                                    self.auth.error = None;
                                }
                            });
                        });
                });

                auth_ui(ui, app_ctx, &mut self.auth);

                if matches!(self.mode, ServerModalMode::Add)
                    && !app_ctx.logged_in()
                    && !has_remote_server
                {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("New to Rerun DB?");
                        if ui
                            .re_inline_hyperlink("See what it does", "https://rerun.com/db")
                            .clicked()
                        {
                            re_analytics::record(|| {
                                re_analytics::event::ConnectDialogRerunDbClicked {}
                            });
                        }
                    });
                }

                ui.add_space(24.0);

                let save_text = match &self.mode {
                    ServerModalMode::Add => "Connect",
                    ServerModalMode::Edit(_) => "Save",
                };

                let origin = host.map(|host| re_uri::Origin {
                    scheme: self.scheme,
                    host,
                    port: self.port,
                });

                // `None` if the credentials are not ready; `auth_ui` shows why.
                let credentials = match &self.auth.kind {
                    AuthKind::Token(token) => Jwt::try_from(token.clone())
                        .ok()
                        .map(|jwt| Some(re_redap_client::Credentials::Token(jwt))),
                    AuthKind::RerunAccount(_) => app_ctx
                        .logged_in()
                        .then_some(Some(re_redap_client::Credentials::Stored)),
                    AuthKind::None => Some(None),
                };

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let enabled = origin.is_ok() && credentials.is_some();
                    let save_button_response = ui
                        .add_enabled(enabled, egui::Button::new(save_text).primary().size_small());

                    if let Ok(origin) = origin
                        && let Some(credentials) = credentials
                        && (save_button_response.clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        self.auth.reset_login_flow();
                        ui.close();

                        if let ServerModalMode::Edit(edit) = &self.mode {
                            app_ctx
                                .command_sender
                                .send_system(SystemCommand::RemoveRedapServer(edit.origin.clone()));
                        }

                        let on_add: Box<dyn FnOnce() + Send> =
                            if let ServerModalMode::Edit(EditRedapServerModalCommand {
                                open_on_success: Some(url),
                                ..
                            }) = &self.mode
                            {
                                let egui_ctx = ui.ctx().clone();
                                let url = url.clone();
                                Box::new(move || {
                                    egui_ctx.open_url(OpenUrl::same_tab(url));
                                })
                            } else {
                                let command_sender = app_ctx.command_sender.clone();
                                let origin = origin.clone();
                                Box::new(move || {
                                    command_sender.send_system(SystemCommand::SetRoute(
                                        Route::RedapServer(origin),
                                    ));
                                })
                            };

                        re_quota_channel::send_crossbeam(
                            ctx.command_sender,
                            Command::AddServer(AddServerCommand {
                                origin: origin.clone(),
                                credentials,
                                lifetime: ServerLifetime::Remembered,
                                on_add: Some(on_add),
                            }),
                        )
                        .ok();
                    }

                    let cancel_button_response = ui.add(egui::Button::new("Cancel").size_small());
                    if cancel_button_response.clicked() {
                        let default_auth_kind = if app_ctx.login_enabled {
                            AuthKind::RerunAccount(None)
                        } else {
                            AuthKind::None
                        };
                        self.auth = Authentication::new(default_auth_kind);
                        self.auth.reset_login_flow();
                        ui.close();
                    }
                });
            },
        );

        // reset login flow if modal was just closed (e.g., by backdrop click)
        if was_open && !self.modal.is_open() {
            re_log::debug!("modal closed; reset login flow");
            self.auth.reset_login_flow();
        }
    }
}

fn auth_ui(ui: &mut egui::Ui, ctx: &AppContext<'_>, auth: &mut Authentication) {
    match &mut auth.kind {
        AuthKind::RerunAccount(login_flow) => {
            ui.label("Account login");

            if let Some(flow) = login_flow {
                // Login flow is in progress - show login buttons or loading indicator
                let was_started = flow.is_started();
                match flow.ui(ui, ctx.command_sender) {
                    Some(LoginFlowResult::Success) => {
                        auth.error = None;
                        auth.reset_login_flow();
                    }
                    Some(LoginFlowResult::Failure(err)) => {
                        auth.error = Some(err);
                        auth.reset_login_flow();
                    }
                    None => {
                        if !was_started && flow.is_started() {
                            auth.error = None;
                        }
                    }
                }
            } else if let Some(logged_in) = &ctx.auth_context {
                // User is logged in
                ui.horizontal(|ui| {
                    ui.label("Continue as");
                    ui.label(RichText::new(&logged_in.email).strong());

                    ui.weak("or");

                    if ui
                        .link(RichText::new("log out").color(ui.tokens().text_subdued))
                        .clicked()
                    {
                        ctx.command_sender.send_system(SystemCommand::Logout);
                    }
                });
            } else {
                // User is not logged in - start the login flow to show buttons
                auth.start_login_flow(ui, ctx.login_signed_in_url);
            }

            if let Some(error) = &auth.error {
                ui.error_label(error.to_string());
            }
        }

        AuthKind::Token(token) => {
            ui.label("Access token (will be stored in plain text)");

            let jwt = (!token.is_empty())
                .then(|| Jwt::try_from(token.clone()))
                .transpose();

            ui.add(
                egui::TextEdit::singleline(token)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .invalid(jwt.is_err()),
            );
        }

        AuthKind::None => {
            // No UI needed for "No authentication"
        }
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::Queryable as _;
    use re_test_context::TestContext;

    use super::*;

    #[test]
    fn edit_server_without_login_hides_account_login_and_shows_access_token() {
        let test_context = TestContext::new();
        let origin: re_uri::Origin = "rerun+https://api.latest-eu.cloud.rerun.io:443"
            .parse()
            .expect("valid origin");
        test_context
            .connection_registry
            .set_credentials(&origin, re_redap_client::Credentials::Stored);

        let mut modal = ServerModal::default();
        modal.open(
            ServerModalMode::Edit(EditRedapServerModalCommand {
                origin,
                open_on_success: None,
                title: None,
            }),
            &test_context.connection_registry,
            false,
        );

        let (command_sender, _command_receiver) = crossbeam::channel::bounded(1);
        let modal = std::cell::RefCell::new(modal);
        let mut harness = test_context
            .setup_kittest_for_rendering_ui([560.0, 420.0])
            .with_accessibility_check(false)
            .build_ui(|ui| {
                test_context.run(&ui.ctx().clone(), |viewer_ctx| {
                    let ctx = Context {
                        command_sender: &command_sender,
                    };
                    modal.borrow_mut().ui(&viewer_ctx.app_ctx, &ctx, ui, false);
                });
            });
        harness.run();

        assert!(harness.query_by_label("Account login").is_none());
        assert!(harness.query_by_label("Access token").is_some());
        assert!(harness.query_by_label("No authentication").is_some());

        harness.get_by_label("Access token").click();
        harness.run();
        assert!(
            harness
                .query_by_label("Access token (will be stored in plain text)")
                .is_some()
        );
    }
}
