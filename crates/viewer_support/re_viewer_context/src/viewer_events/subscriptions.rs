use std::sync::{Arc, Weak};

use parking_lot::Mutex;

use super::ViewerEvent;

type Callback = dyn Fn(&ViewerEvent) + Send + Sync;

/// Keep this handle alive for as long as the callback should receive events.
#[must_use = "dropping the subscription removes the listener"]
pub struct ViewerEventSubscription {
    _callback: Arc<Callback>,
}

/// All subscribers to one viewer, including its host and any custom views.
#[derive(Default)]
pub struct ViewerEvents {
    listeners: Mutex<Vec<Weak<Callback>>>,
}

impl ViewerEvents {
    /// Receive future events on the viewer thread until the returned handle is dropped.
    /// Callbacks run with the listener list locked. They must not call `subscribe` or
    /// `dispatch` on the same registry. Dropping a subscription is safe.
    pub fn subscribe(
        &self,
        callback: impl Fn(&ViewerEvent) + Send + Sync + 'static,
    ) -> ViewerEventSubscription {
        let callback: Arc<Callback> = Arc::new(callback);
        self.listeners.lock().push(Arc::downgrade(&callback));
        ViewerEventSubscription {
            _callback: callback,
        }
    }

    /// Call listeners synchronously on the viewer thread, in registration order.
    pub fn dispatch(&self, event: &ViewerEvent) {
        self.listeners.lock().retain(|listener| {
            let Some(callback) = listener.upgrade() else {
                return false;
            };
            callback(event);
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ViewerEventKind;

    #[test]
    fn dispatch_prunes_dropped_listeners_and_keeps_live_ones() {
        let events = ViewerEvents::default();
        let event = ViewerEvent {
            application_id: "app".into(),
            recording_id: "rec".into(),
            segment_id: None,
            kind: ViewerEventKind::Play,
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let subscribe = |name| {
            let calls = Arc::clone(&calls);
            events.subscribe(move |_| calls.lock().push(name))
        };
        let first = subscribe("first");
        let _second = subscribe("second");

        events.dispatch(&event);
        drop(first);
        events.dispatch(&event);

        assert_eq!(*calls.lock(), ["first", "second", "second"]);
        assert_eq!(events.listeners.lock().len(), 1);
    }
}
