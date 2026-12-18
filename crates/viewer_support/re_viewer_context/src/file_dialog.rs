use crate::CommandSender;

fn is_safe_filename_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.')
}

/// Replace "dangerous" characters by a safe one.
pub fn sanitize_file_name(file_name: &str) -> String {
    file_name.replace(|c: char| !is_safe_filename_char(c), "-")
}

impl CommandSender {
    /// Save some bytes to disk, after first showing a save dialog.
    ///
    /// On web, this starts a browser download of `file_name` instead, and `title` is unused.
    ///
    /// [This may only be called on the main thread](https://docs.rs/rfd/latest/rfd/#macos-non-windowed-applications-async-and-threading).
    #[allow(clippy::allow_attributes, clippy::unused_self)] // Not used on Wasm
    #[cfg_attr(target_arch = "wasm32", expect(clippy::needless_pass_by_value))] // `title` and `data` are only consumed on native
    pub fn save_file_dialog(
        &self,
        _: re_capabilities::MainThreadToken,
        file_name: &str,
        #[allow(clippy::allow_attributes, unused_variables)] title: String, // only used on native
        data: Vec<u8>,
    ) {
        re_tracing::profile_function!();

        let file_name = sanitize_file_name(file_name);

        cfg_select! {
            target_arch = "wasm32" => {
                // Web
                match re_web::browser::download_file(&file_name, &data) {
                    Ok(()) => re_log::info!("Started downloading {file_name:?}."),
                    Err(err) => re_log::error!("File download failed: {err}"),
                }
            }
            _ => {
                // Native
                let path = {
                    re_tracing::profile_scope!("file_dialog");
                    rfd::FileDialog::new()
                        .set_file_name(file_name)
                        .set_title(title)
                        .save_file()
                };
                if let Some(path) = path {
                    use crate::SystemCommandSender as _;
                    self.send_system(crate::SystemCommand::FileSaver(Box::new(move || {
                        std::fs::write(&path, &data)?;
                        Ok(path)
                    })));
                }
            }
        }
    }
}
