//! This example shows how to add custom Views to the Rerun Viewer.

use rerun::external::{
    re_build_info, re_crash_handler, re_log, re_memory, re_relay_server, re_viewer, tokio,
};

mod color_coordinate_config;
mod points3d_color_view;
mod points3d_color_visualizer;

// By using `re_memory::AccountingAllocator` Rerun can keep track of exactly how much memory it is using,
// and prune the data store when it goes above a certain limit.
// By using `mimalloc` we get faster allocations.
#[global_allocator]
static GLOBAL: re_memory::AccountingAllocator<mimalloc::MiMalloc> =
    re_memory::AccountingAllocator::new(mimalloc::MiMalloc);

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let main_thread_token = rerun::MainThreadToken::i_promise_i_am_on_the_main_thread();

    // Direct calls using the `log` crate to stderr. Control with `RUST_LOG=debug` etc.
    re_log::setup_logging();

    // Install handlers for panics and crashes that prints to stderr and send
    // them to Rerun analytics (if the `analytics` feature of `rerun` is on).
    re_crash_handler::install_crash_handlers(re_build_info::build_info!());

    // Listen for gRPC connections from Rerun's logging SDKs.
    // There are other ways of "feeding" the viewer though - all you need is a `re_log_channel::LogReceiver`.
    let (rx, _grpc_server_handle) = re_relay_server::spawn_with_recv(
        re_relay_server::ServerListener::bind(
            "127.0.0.1:9876".parse()?,
            re_relay_server::IfPortInUse::Fail,
        )?,
        Default::default(),
        re_relay_server::shutdown::never(),
    );

    let startup_options = re_viewer::StartupOptions::default();

    // This is used for analytics, if the `analytics` feature of `rerun` is on
    let app_env = re_viewer::AppEnvironment::Custom("My extended Rerun Viewer".to_owned());

    println!(
        "This example starts a custom Rerun Viewer that is ready to accept data… you have to give it some!"
    );
    println!(
        "Try for example to run: `cargo run -p minimal_options -- --connect` in another terminal instance."
    );

    re_viewer::run_native_app(
        main_thread_token,
        Box::new(move |cc| {
            let mut app = re_viewer::App::new(
                main_thread_token,
                re_build_info::build_info!(),
                app_env,
                startup_options,
                cc,
                None,
                re_viewer::AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen().expect(
                    "Could not get a runtime handle from the current Tokio runtime or Wasm bindgen.",
                ),
            );
            app.add_log_receiver(rx);

            // Register reflection + component UI for our hand-written blueprint property.
            let color_coordinates_archetype =
                <color_coordinate_config::ColorCoordinatesConfiguration as rerun::Archetype>::name(
                );
            app.add_archetype_reflection(
                color_coordinates_archetype,
                color_coordinate_config::ColorCoordinatesConfiguration::reflection(),
            );
            app.component_ui_registry_mut()
                .add_singleline_edit_or_view::<color_coordinate_config::ColorCoordinatesMode>(
                    |_ctx, ui, value| {
                        color_coordinate_config::edit_view_color_coordinates_mode(ui, value)
                    },
                );

            // Register the custom view class and its visualizer/fallbacks.
            app.add_view_class::<points3d_color_view::ColorCoordinatesView>(
                rerun::reflection::ViewReflection {
                    applicability: rerun::reflection::ViewApplicability::Archetypes(vec![
                        <rerun::archetypes::Points3D as rerun::Archetype>::name(),
                    ]),
                    property_archetypes: vec![color_coordinates_archetype],
                    ..Default::default()
                },
            )
            .unwrap();

            Ok(Box::new(app))
        }),
        None,
    )?;

    Ok(())
}
