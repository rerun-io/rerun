use std::sync::Arc;

use re_entity_db::EntityDb;
use re_log_types::{TimeReal, Timeline};
use re_viewer_context::{
    ContainerId, Item, ItemCollection, ItemContext, ViewId, ViewerEventSubscription, ViewerEvents,
};
use re_viewport_blueprint::ViewportBlueprint;

pub use re_viewer_context::{SelectionChangeItem, ViewerEvent, ViewerEventKind};

fn get_position(context: Option<&ItemContext>) -> Option<glam::Vec3> {
    match context {
        Some(ItemContext::TwoD { pos, .. }) => Some(*pos),
        Some(ItemContext::ThreeD { pos, .. }) => *pos,
        _ => None,
    }
}

fn get_view_name(blueprint: &ViewportBlueprint, view_id: &ViewId) -> Option<String> {
    blueprint
        .view(view_id)
        .map(|view| view.display_name_or_default().as_ref().to_owned())
}

fn get_container_name(blueprint: &ViewportBlueprint, container_id: &ContainerId) -> Option<String> {
    blueprint
        .container(container_id)
        .map(|container| container.display_name_or_default().as_ref().to_owned())
}

fn selection_change_item(
    item: &Item,
    context: Option<&ItemContext>,
    blueprint: &ViewportBlueprint,
) -> Option<SelectionChangeItem> {
    match item {
        Item::StoreId(_)
        | Item::AppId(_)
        | Item::ComponentPath(_)
        | Item::DataSource(_)
        | Item::RedapEntry { .. }
        | Item::RedapServer(_)
        | Item::TableId(_) => None,
        Item::View(view_id) => Some(SelectionChangeItem::View {
            view_id: *view_id,
            view_name: if let Some(name) = get_view_name(blueprint, view_id) {
                name
            } else {
                re_log::debug!("failed to get view name for view id {view_id}");
                return None;
            },
        }),
        Item::Container(container_id) => Some(SelectionChangeItem::Container {
            container_id: *container_id,
            container_name: if let Some(name) = get_container_name(blueprint, container_id) {
                name
            } else {
                re_log::debug!("failed to get container name for container id {container_id}");
                return None;
            },
        }),

        Item::DataResult(data_result) => Some(SelectionChangeItem::Entity {
            entity_path: data_result.instance_path.entity_path.clone(),
            instance_id: data_result.instance_path.instance,
            view_name: get_view_name(blueprint, &data_result.view_id),
            position: get_position(context),
        }),
        Item::InstancePath(instance_path) => Some(SelectionChangeItem::Entity {
            entity_path: instance_path.entity_path.clone(),
            instance_id: instance_path.instance,
            view_name: None,
            position: get_position(context),
        }),
    }
}

pub type ViewerEventCallback = Arc<dyn Fn(&ViewerEvent) + Send + Sync>;

pub struct ViewerEventDispatcher {
    pub events: ViewerEvents,
    _host: Option<ViewerEventSubscription>,
}

impl ViewerEventDispatcher {
    pub fn new(on_event: Option<ViewerEventCallback>) -> Self {
        let events = ViewerEvents::default();
        let host = on_event.map(|callback| events.subscribe(move |event| callback(event)));
        Self {
            events,
            _host: host,
        }
    }

    #[inline]
    pub fn on_play_state_change(&self, db: &EntityDb, playing: bool) {
        self.dispatch(
            db,
            if playing {
                ViewerEventKind::Play
            } else {
                ViewerEventKind::Pause
            },
        );
    }

    #[inline]
    pub fn on_time_update(&self, db: &EntityDb, time: TimeReal) {
        self.dispatch(db, ViewerEventKind::TimeUpdate { time });
    }

    #[inline]
    pub fn on_timeline_change(&self, db: &EntityDb, timeline: Timeline, time: TimeReal) {
        self.dispatch(
            db,
            ViewerEventKind::TimelineChange {
                timeline_name: *timeline.name(),
                time,
            },
        );
    }

    #[inline]
    pub fn on_selection_change(
        &self,
        db: &EntityDb,
        items: &ItemCollection,
        viewport_blueprint: &ViewportBlueprint,
    ) {
        self.dispatch(
            db,
            ViewerEventKind::SelectionChange {
                items: items
                    .iter()
                    .filter_map(|(item, ctx)| {
                        selection_change_item(item, ctx.as_ref(), viewport_blueprint)
                    })
                    .collect(),
            },
        );
    }

    /// NOTE: The `db` should be the one for the new recording
    #[inline]
    pub fn on_recording_open(&self, db: &EntityDb) {
        let source = db
            .store_info()
            .map(|info| info.store_source.clone())
            .unwrap_or(re_log_msg::StoreSource::Unknown);
        self.dispatch(
            db,
            ViewerEventKind::RecordingOpen {
                source: match &source {
                    re_log_msg::StoreSource::Unknown => "unknown",
                    re_log_msg::StoreSource::CSdk => "cpp",
                    re_log_msg::StoreSource::PythonSdk(_python_version) => "python",
                    re_log_msg::StoreSource::RustSdk => "rust",
                    re_log_msg::StoreSource::File { file_source: _ } => "file",
                    re_log_msg::StoreSource::Viewer => "viewer",
                    re_log_msg::StoreSource::Other(v) => v.as_str(),
                }
                .into(),
                version: db
                    .store_info()
                    .and_then(|info| info.store_version)
                    .map(|version| version.to_string()),
            },
        );
    }

    fn dispatch(&self, db: &EntityDb, kind: ViewerEventKind) {
        let segment_id = db.redap_uri().and_then(|uri| uri.segment_id.clone());
        self.events.dispatch(&ViewerEvent {
            application_id: db.application_id().clone(),
            recording_id: db.recording_id().clone(),
            segment_id,
            kind,
        });
    }
}
