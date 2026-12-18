// Types are based on `crates/viewer_support/re_viewer_context/src/viewer_events/mod.rs`.
// Important: The event names defined here are `snake_case` versions
// of their `PascalCase` counterparts on the Rust side.
/**
 * An event produced in the Viewer.
 *
 * @category Events and selection
 */
export type ViewerEvent =
  | PlayEvent
  | PauseEvent
  | TimeUpdateEvent
  | TimelineChangeEvent
  | SelectionChangeEvent
  | RecordingOpenEvent;

/**
 * Properties available on all {@link ViewerEvent} types.
 *
 * @category Events and selection
 */
export interface ViewerEventBase {
  applicationId: string;
  /** @deprecated Since 0.43.0. Use `applicationId` instead. */
  "application_id": string;
  recordingId: string;
  /** @deprecated Since 0.43.0. Use `recordingId` instead. */
  "recording_id": string;
  /** The segment of the recording's dataset, if it was opened from a Rerun server. */
  segmentId?: string;
  /** @deprecated Since 0.43.0. Use `segmentId` instead. */
  "segment_id"?: string;
  /** @deprecated Since 0.43.0. Use `segmentId` instead. */
  "partition_id"?: string;
}

/**
 * Fired when the timeline starts playing.
 *
 * @category Events and selection
 */
export interface PlayEvent extends ViewerEventBase {
  type: "play";
}

/**
 * Fired when the timeline stops playing.
 *
 * @category Events and selection
 */
export interface PauseEvent extends ViewerEventBase {
  type: "pause";
}

/**
 * Fired when the timepoint changes.
 *
 * @category Events and selection
 */
export interface TimeUpdateEvent extends ViewerEventBase {
  type: "time_update";
  time: number;
}

/**
 * Fired when a different timeline is selected.
 *
 * @category Events and selection
 */
export interface TimelineChangeEvent extends ViewerEventBase {
  type: "timeline_change";
  timeline: string;
  time: number;
}

/**
 * Fired when the selection changes.
 *
 * This event is fired each time any part of the event payload changes,
 * this includes for example clicking on different parts of the same
 * entity in a 2D or 3D view.
 *
 * @category Events and selection
 */
export interface SelectionChangeEvent extends ViewerEventBase {
  type: "selection_change";
  items: SelectionChangeItem[];
}

/**
 * Fired when a new recording is opened in the Viewer.
 *
 * For `rrd` file or stream, a recording is considered "open" after
 * enough information about the recording, such as its ID and source,
 * is received.
 *
 * Contains some basic information about the origin of the recording.
 *
 * @category Events and selection
 */
export interface RecordingOpenEvent extends ViewerEventBase {
  type: "recording_open";

  /**
   * Where the recording came from.
   *
   * The value should be considered unstable, which is why we don't
   * list the possible values here.
   */
  source: string;

  /**
   * Version of the SDK used to create this recording.
   *
   * Uses semver format.
   */
  version?: string;
}

// A bit of TypeScript metaprogramming to automatically produce a
// mapping of event names to event payloads given the above type
// definitions.

// Yield the event with type `K`.
type GetViewerEvent<K> = Extract<ViewerEvent, { type: K }>;

// `ViewerEvent` is a union of all events, so its `type` field
// is a union of all `type` fields.
type ViewerEventNames = ViewerEvent["type"];

// For every event, get its payload type.
type ViewerEventMap = {
  [K in ViewerEventNames]: GetViewerEvent<K>;
};

/**
 * Selected an entity, or an instance of an entity.
 *
 * If the entity was selected within a view, then this also
 * includes the view's name.
 *
 * If the entity was selected within a 2D or 3D space view,
 * then this also includes the position.
 *
 * @category Events and selection
 */
export interface EntityItem {
  type: "entity";

  entityPath: string;
  /** @deprecated Since 0.43.0. Use `entityPath` instead. */
  "entity_path": string;
  instanceId?: number;
  /** @deprecated Since 0.43.0. Use `instanceId` instead. */
  "instance_id"?: number;
  viewName?: string;
  /** @deprecated Since 0.43.0. Use `viewName` instead. */
  "view_name"?: string;
  position?: [number, number, number];
}

/**
 * Selected a view.
 *
 * @category Events and selection
 */
export interface ViewItem {
  type: "view";
  viewId: string;
  /** @deprecated Since 0.43.0. Use `viewId` instead. */
  "view_id": string;
  viewName: string;
  /** @deprecated Since 0.43.0. Use `viewName` instead. */
  "view_name": string;
}

/**
 * Selected a container.
 *
 * @category Events and selection
 */
export interface ContainerItem {
  type: "container";
  containerId: string;
  /** @deprecated Since 0.43.0. Use `containerId` instead. */
  "container_id": string;
  containerName: string;
  /** @deprecated Since 0.43.0. Use `containerName` instead. */
  "container_name": string;
}

/**
 * A single item in a selection.
 *
 * @category Events and selection
 */
export type SelectionChangeItem = EntityItem | ViewItem | ContainerItem;

/**
 * Events emitted by {@link WebViewer} without a subscription to the viewer.
 *
 * @category Events and selection
 */
export interface LocalEvents {
  /** Whether the web viewer is now in fullscreen mode. */
  fullscreen: boolean;

  /** The web viewer has finished starting. */
  ready: void;
}

/**
 * All events supported by {@link WebViewer}, including {@link LocalEvents}.
 *
 * @category Events and selection
 */
export interface WebViewerEvents extends ViewerEventMap, LocalEvents {}

// This abomination is a mapped type with key filtering, and is used to split the events
// into those which take no value in their callback, and those which do.
// https://www.typescriptlang.org/docs/handbook/2/mapped-types.html#key-remapping-via-as
/** @category Events and selection */
export type EventsWithValue = {
  [
    K in keyof WebViewerEvents as WebViewerEvents[K] extends void ? never : K
  ]: WebViewerEvents[K] extends any[] ? WebViewerEvents[K] : [WebViewerEvents[K]];
};

/** @category Events and selection */
export type EventsWithoutValue = {
  [K in keyof WebViewerEvents as WebViewerEvents[K] extends void ? K : never]: WebViewerEvents[K];
};
