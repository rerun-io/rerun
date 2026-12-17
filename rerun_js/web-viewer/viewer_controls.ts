import type { LocalEvents, ViewerEvent, WebViewerEvents } from "./viewer_events.js";
import { camelCaseKeys, normalizeOptions, withLegacyFields } from "./compat.js";
import { create, type MessageInitShape } from "@bufbuild/protobuf";
import {
  GetTransformGraphRequest_EdgeFilter as GetTransformGraphRequestEdgeFilter,
  GetTransformGraphRequest_FrameFilter as GetTransformGraphRequestFrameFilter,
  ViewerControlRequestSchema,
  type GetSelectionResponse,
  type GetStateResponse,
  PlayState as ProtoPlayState,
  type QueryViewLatestAtRequestSchema,
  type QueryViewLatestAtResponse,
  type RecordingEntitySchema,
  type TimeCursor as ProtoTimeCursor,
  type ViewerCommand as ProtoViewerCommand,
  type ViewerControlRequest,
  type ViewerControlResponse,
  type ViewerTimeline as ProtoViewerTimeline,
} from "./proto/rerun/v1alpha1/viewer_control_pb.js";
import { EntryKind as ProtoEntryKind } from "./proto/rerun/v1alpha1/cloud_pb.js";
import { TimeType as ProtoTimeType } from "./proto/rerun/v1alpha1/common_pb.js";
import { parseExactJson, stringifyExactJson } from "./exact_json.js";
import type { BlueprintStoreId, RecordingStoreId, StoreId } from "./store_id.js";

/**
 * A UUID in the hyphenated form, e.g. `67e55044-10b1-426f-9247-bb680e5fe0c8`.
 *
 * @category Viewer state and diagnostics
 */
export type Uuid = string;

/**
 * What the viewer shows, as {@link WebViewer.getState} reports it.
 *
 * @category Viewer state and diagnostics
 */
export interface ViewerState {
  /** Where the viewer is, for {@link WebViewer.setLocation}. Empty if that has no location. */
  location: string;

  /** The active recording. */
  activeStoreId?: RecordingStoreId;
  /** @deprecated Since 0.43.0. Use `activeStoreId` instead. */
  "active_store_id"?: RecordingStoreId;

  /** Every recording open in the viewer. */
  recordings: ViewerRecording[];

  /** The views of the active recording's blueprint. */
  views: ViewerView[];

  /** What the viewer is still loading, empty once everything has arrived. */
  loading: ViewerLoadingSource[];

  /** The servers in the viewer's left panel. */
  servers: ViewerServer[];

  /** The origin of the Rerun DB server the viewer hosts, if any. */
  catalogUrl?: string;
  /** @deprecated Since 0.43.0. Use `catalogUrl` instead. */
  "catalog_url"?: string;

  /** The version of the viewer. */
  viewerVersion?: string;
  /** @deprecated Since 0.43.0. Use `viewerVersion` instead. */
  "viewer_version"?: string;
}

/**
 * A recording open in the viewer.
 *
 * @category Viewer state and diagnostics
 */
export interface ViewerRecording {
  /** The recording's store id. */
  storeId: RecordingStoreId;
  /** @deprecated Since 0.43.0. Use `storeId` instead. */
  "store_id": RecordingStoreId;

  /** The location that shows this recording, for {@link WebViewer.setLocation}. */
  location: string;

  /** The recording's timelines. */
  timelines: ViewerTimeline[];

  /** The recording's time cursor, if it has one. */
  currentTime?: TimeCursor;
  /** @deprecated Since 0.43.0. Use `currentTime` instead. */
  "current_time"?: TimeCursor;

  /** Whether the time cursor is paused, playing, or following the latest data. */
  playState?: PlayState;
  /** @deprecated Since 0.43.0. Use `playState` instead. */
  "play_state"?: PlayState;
}

/**
 * A timeline of a recording.
 *
 * @category Timelines and playback
 */
export interface ViewerTimeline {
  /** The timeline's name. */
  name: string;

  /** What kind of time the timeline holds. */
  timeType?: TimeType;
  /** @deprecated Since 0.43.0. Use `timeType` instead. */
  "time_type"?: TimeType;

  /** The first and last time on the timeline, if it has any data. */
  timeRange?: TimeRange;
  /** @deprecated Since 0.43.0. Use `timeRange` instead. */
  "time_range"?: TimeRange;

  /**
   * Where the time cursor is on this timeline, in its own unit.
   *
   * Each timeline keeps its own position, so this is also set for timelines other than the active one.
   * Absent if the cursor has never been on it.
   */
  currentTime?: bigint;
  /** @deprecated Since 0.43.0. Use `currentTime` instead. */
  "current_time"?: bigint;
}

/**
 * Where a recording's time cursor is.
 *
 * @category Timelines and playback
 */
export interface TimeCursor {
  /** The timeline the cursor is on. */
  timeline: string;

  /** What kind of time the timeline holds. */
  timeType?: TimeType;
  /** @deprecated Since 0.43.0. Use `timeType` instead. */
  "time_type"?: TimeType;

  /** The cursor's time, in the timeline's own unit, if it is set. */
  time?: bigint;
}

/**
 * A range of time, in the timeline's own unit, both ends inclusive.
 *
 * @category Timelines and playback
 */
export interface TimeRange {
  start: bigint;
  end: bigint;
}

/**
 * What kind of time a timeline holds, and so the unit of its times:
 * a sequence index, a duration in nanoseconds, or a timestamp in nanoseconds since the Unix epoch.
 *
 * @category Timelines and playback
 */
export type TimeType = "sequence" | "duration" | "timestamp";

/**
 * Whether a time cursor is paused, playing, or following the latest data as it arrives.
 *
 * @category Timelines and playback
 */
export type PlayState = "paused" | "playing" | "following";

/**
 * A view of the current blueprint.
 *
 * @category Viewer state and diagnostics
 */
export interface ViewerView {
  viewId: Uuid;
  /** @deprecated Since 0.43.0. Use `viewId` instead. */
  "view_id": Uuid;

  /** The view's class, e.g. `Spatial3D`. */
  class: string;

  name: string;

  /** The view's origin entity path. */
  origin: string;

  visible: boolean;

  /** The warnings and errors the view reported the last time it was shown. */
  reports: ViewerReport[];
}

/**
 * What {@link ViewContext.latestAt} read.
 *
 * @category Viewer state and diagnostics
 */
export interface ViewLatestAt {
  /** Timeline and time of the read. An unset cursor time means the latest data. */
  time?: TimeCursor;

  /**
   * Each requested component name maps to an array of [component values](./component-values.md), even for a single instance.
   * Components with no value are absent even when `awaitingData` is false.
   */
  components: Partial<Record<string, unknown[]>>;

  /**
   * Whether loading data could change this result. Values can be present but provisional.
   * This is always true while the recording manifest is loading. Query again later.
   */
  awaitingData: boolean;
}

/**
 * A warning or an error a view reported.
 *
 * @category Viewer state and diagnostics
 */
export interface ViewerReport {
  /** `warning` or `error`. */
  severity: string;

  summary: string;
  details?: string;
}

/**
 * A server in the viewer's left panel.
 *
 * @category Viewer state and diagnostics
 */
export interface ViewerServer {
  origin: string;

  /** The server's datasets and tables. */
  entries: ViewerServerEntry[];

  /** Why the viewer could not list the server's entries, if it could not. */
  error?: string;
}

/**
 * A dataset or table on a server.
 *
 * @category Viewer state and diagnostics
 */
export interface ViewerServerEntry {
  name: string;
  kind?: EntryKind;

  /** The entry's URL, for {@link WebViewer.open} or {@link WebViewer.setLocation}. */
  url: string;
}

/**
 * What kind of entry a server holds.
 *
 * @category Viewer state and diagnostics
 */
export type EntryKind =
  | "dataset"
  | "dataset_view"
  | "table"
  | "table_view"
  | "blueprint_dataset"
  | "asset_dataset";

/**
 * Something the viewer is still loading.
 *
 * @category Viewer state and diagnostics
 */
export interface ViewerLoadingSource {
  /** What is being loaded: a file path, a URL's display name, or a segment id. */
  name: string;

  /** The same thing the viewer's own loading screen says. */
  status: string;
}

/**
 * What the user has selected in the viewer, as {@link WebViewer.getSelection} reports it.
 *
 * @category Events and selection
 */
export interface Selection {
  /** The recording that the selected entities and components belong to: the active recording. */
  storeId?: StoreId;

  /** The selected items, in selection order. Empty if nothing is selected. */
  items: SelectedItem[];
}

/**
 * One selected item.
 *
 * @category Events and selection
 */
export type SelectedItem =
  | {
      type: "entity";
      entityPath: string;

      /** The index of the selected instance, e.g. one point of a point cloud. Absent when the whole entity is selected. */
      instance?: bigint;

      /** The view it was selected in, as a `viewId` from {@link WebViewer.getState}. Absent when selected outside of a view. */
      viewId?: Uuid;
    }
  | {
      type: "component";
      entityPath: string;

      /** The component, e.g. `Points3D:positions`. */
      component: string;
    }
  | {
      type: "view";
      viewId: Uuid;
    }
  | {
      type: "container";
      containerId: Uuid;
    }
  | {
      type: "recording";
      storeId: StoreId;
    };

/** The public {@link Selection} of a `GetSelection` response, leaving out kinds this version does not know. */
function selectionOf(selection: GetSelectionResponse): Selection {
  const items: SelectedItem[] = [];
  for (const { kind } of selection.items) {
    switch (kind.case) {
      case "entity":
        items.push({
          type: "entity",
          entityPath: kind.value.entityPath,
          instance: kind.value.instance,
          viewId: kind.value.viewId?.uuid,
        });
        break;
      case "component":
        items.push({
          type: "component",
          entityPath: kind.value.entityPath,
          component: kind.value.component,
        });
        break;
      case "view":
        items.push({ type: "view", viewId: kind.value.viewId?.uuid ?? "" });
        break;
      case "container":
        items.push({ type: "container", containerId: kind.value.containerId?.uuid ?? "" });
        break;
      case "recording":
        items.push({ type: "recording", storeId: kind.value.storeId as StoreId });
        break;
    }
  }
  return { storeId: selection.storeId as StoreId | undefined, items };
}

/** The public {@link ViewerState} of a `GetState` response. */
export function viewerStateOf(state: GetStateResponse): ViewerState {
  return withLegacyFields({
    location: state.location,
    activeStoreId: state.activeStoreId as RecordingStoreId | undefined,
    recordings: state.recordings.map((recording) => ({
      storeId: recording.storeId as RecordingStoreId,
      location: recording.location,
      timelines: recording.timelines.map(timelineOf),
      playState: playStateOf(recording.playState),
      currentTime: timeCursorOf(recording.currentTime),
    })),
    views: state.views.map((view) => ({
      viewId: view.viewId,
      class: view.class,
      name: view.name,
      origin: view.origin,
      visible: view.visible,
      reports: view.reports.map(({ severity, summary, details }) => ({
        severity,
        summary,
        details,
      })),
    })),
    loading: state.loading.map(({ name, status }) => ({ name, status })),
    servers: state.servers.map((server) => ({
      origin: server.origin,
      entries: server.entries.map((entry) => ({
        name: entry.name,
        kind: entryKindOf(entry.kind),
        url: entry.url,
      })),
      error: server.error,
    })),
    catalogUrl: state.catalogUrl,
    viewerVersion: state.viewerVersion,
  });
}

function playStateOf(playState: ProtoPlayState): PlayState | undefined {
  switch (playState) {
    case ProtoPlayState.PAUSED:
      return "paused";
    case ProtoPlayState.PLAYING:
      return "playing";
    case ProtoPlayState.FOLLOWING:
      return "following";
    default:
      return undefined;
  }
}

function playStateToProto(playState: PlayState | undefined): ProtoPlayState | undefined {
  switch (playState) {
    case "paused":
      return ProtoPlayState.PAUSED;
    case "playing":
      return ProtoPlayState.PLAYING;
    case "following":
      return ProtoPlayState.FOLLOWING;
    default:
      return undefined;
  }
}

function timeTypeOf(timeType: ProtoTimeType | undefined): TimeType | undefined {
  switch (timeType) {
    case ProtoTimeType.SEQUENCE:
      return "sequence";
    case ProtoTimeType.DURATION_NS:
      return "duration";
    case ProtoTimeType.TIMESTAMP_NS:
      return "timestamp";
    default:
      return undefined;
  }
}

function timeCursorOf(cursor: ProtoTimeCursor | undefined): TimeCursor | undefined {
  if (!cursor) return undefined;
  return withLegacyFields({
    timeline: cursor.timeline?.name ?? "",
    timeType: timeTypeOf(cursor.timeType),
    time: cursor.time?.time,
  });
}

/** The public {@link ViewLatestAt} of a `QueryViewLatestAt` response. */
function viewLatestAtOf(response: QueryViewLatestAtResponse): ViewLatestAt {
  const components: ViewLatestAt["components"] = Object.create(null);
  for (const { component, json } of response.components) {
    components[component] = parseExactJson(json) as unknown[];
  }
  return {
    time: timeCursorOf(response.time),
    components,
    awaitingData: response.awaitingData,
  };
}

function entryKindOf(kind: ProtoEntryKind): EntryKind | undefined {
  switch (kind) {
    case ProtoEntryKind.DATASET:
      return "dataset";
    case ProtoEntryKind.DATASET_VIEW:
      return "dataset_view";
    case ProtoEntryKind.TABLE:
      return "table";
    case ProtoEntryKind.TABLE_VIEW:
      return "table_view";
    case ProtoEntryKind.BLUEPRINT_DATASET:
      return "blueprint_dataset";
    case ProtoEntryKind.ASSET_DATASET:
      return "asset_dataset";
    default:
      return undefined;
  }
}

/**
 * How severe a {@link ViewerLogEntry} is.
 *
 * @category Viewer state and diagnostics
 */
export type ViewerLogLevel = "INFO" | "WARN" | "ERROR";

/**
 * A log message the viewer emitted, as {@link WebViewer.getLogs} reports it.
 *
 * @category Viewer state and diagnostics
 */
export interface ViewerLogEntry {
  /** Increases by one per message. Pass the last one seen to {@link WebViewer.getLogs} for only what is new. */
  sequence: bigint;

  /** How severe the message is. */
  level: ViewerLogLevel;

  /** The module that logged the message, starting with the crate name. */
  target: string;

  /** The log message. */
  message: string;
}

/** @inline */
interface StoreIdsTarget {
  storeIds: StoreId[];
}

/** @inline */
interface LegacyStoreIdsTarget {
  /** @deprecated Since 0.43.0. Use `storeIds` instead. */
  "store_ids": StoreId[];
}

/**
 * What {@link WebViewer.close} closes:
 * the recordings loaded from these URLs, which also stops loading from them,
 * these recordings by store id, the active recording (`"current"`), or every recording (`"all"`).
 *
 * @category Data sources and store IDs
 */
export type CloseTarget =
  | (string & {})
  | string[]
  | StoreIdsTarget
  | LegacyStoreIdsTarget
  | "current"
  | "all";

/**
 * How {@link WebViewer.open} opens URLs.
 *
 * @category Data sources and store IDs
 */
export interface OpenOptions {
  /** Whether to also show what it opens, making a recording the active one. Defaults to `true`. */
  navigate?: boolean;
}

/**
 * What {@link WebViewer.open} did.
 *
 * @category Data sources and store IDs
 */
export interface OpenResult {
  /** The store ids of the recordings loaded from the URLs. */
  storeIds: RecordingStoreId[];
  /** @deprecated Since 0.43.0. Use `storeIds` instead. */
  "store_ids": RecordingStoreId[];

  /**
   * The URLs, as passed in, whose sources had not finished their initial load when the viewer answered.
   *
   * Empty once everything is loaded. Otherwise, poll {@link WebViewer.getState} until its `loading` list is empty.
   */
  loading: string[];
}

/**
 * Which part of a recording or dataset a schema describes.
 *
 * @category Schemas and transform graphs
 */
export interface SchemaOptions {
  /** Only describe this entity and the entities below it, e.g. `/world/robot`. */
  entityPath?: string;
  /** @deprecated Since 0.43.0. Use `entityPath` instead. */
  "entity_path"?: string;

  /** How many entities to describe at most. Defaults to 100, or to 10000 with `pathsOnly`. */
  maxEntities?: number;
  /** @deprecated Since 0.43.0. Use `maxEntities` instead. */
  "max_entities"?: number;

  /** Name the entities without describing what is logged on them. */
  pathsOnly?: boolean;
  /** @deprecated Since 0.43.0. Use `pathsOnly` instead. */
  "paths_only"?: boolean;
}

/**
 * Which recording {@link WebViewer.getRecordingSchema} describes, and which part of it.
 *
 * @category Schemas and transform graphs
 */
export interface RecordingSchemaOptions extends SchemaOptions {
  /** The recording, as a store id from {@link WebViewer.getState}. If omitted, the active recording. */
  recording?: RecordingStoreId;
}

/**
 * A recording's timelines, entities, and the components logged on them.
 *
 * @category Schemas and transform graphs
 */
export interface RecordingSchema {
  /** The recording that was described, as a store id. */
  recording: RecordingStoreId;

  /** The recording's timelines with their time ranges. */
  timelines: ViewerTimeline[];

  /** The matching entities in path order. */
  entities: EntitySchema[];

  /** How many matching entities got left out because of `maxEntities`. */
  omittedEntities: number;
  /** @deprecated Since 0.43.0. Use `omittedEntities` instead. */
  "omitted_entities": number;
}

/**
 * An entity, with every component ever logged on it.
 *
 * @category Schemas and transform graphs
 */
export interface EntitySchema {
  /** The entity path, e.g. `/world/robot/joints`. */
  entityPath: string;
  /** @deprecated Since 0.43.0. Use `entityPath` instead. */
  "entity_path": string;

  /** The components logged on this entity. Empty with `pathsOnly`. */
  components: ComponentSchema[];
}

/**
 * A component logged on an entity.
 *
 * @category Schemas and transform graphs
 */
export interface ComponentSchema {
  /** The name to pass along in a query, e.g. `Points3D:positions`. */
  component: string;

  /** The archetype it was logged through, e.g. `rerun.archetypes.Points3D`, if any. */
  archetype?: string;

  /** The semantic type of a value, e.g. `rerun.components.Position3D`, if any. */
  componentType?: string;
  /** @deprecated Since 0.43.0. Use `componentType` instead. */
  "component_type"?: string;

  /** Arrow datatype of a single value, e.g. `FixedSizeList(3 x non-null Float32)`. */
  datatype: string;

  /**
   * Whether the component has ever been logged statically.
   *
   * It may also have temporal data, which takes precedence where it exists.
   */
  hasStatic: boolean;
  /** @deprecated Since 0.43.0. Use `hasStatic` instead. */
  "has_static": boolean;
}

/**
 * Which dataset {@link WebViewer.getDatasetSchema} and {@link WebViewer.getDatasetAssetsSchema} describe.
 *
 * @category Schemas and transform graphs
 */
export interface DatasetSchemaOptions extends SchemaOptions {
  /** A dataset `url` from the `servers` of {@link WebViewer.getState}. If omitted, the dataset on screen. */
  datasetUrl?: string;
  /** @deprecated Since 0.43.0. Use `datasetUrl` instead. */
  "dataset_url"?: string;
}

/**
 * The entities of a dataset's segments, and the components logged on them.
 *
 * @category Schemas and transform graphs
 */
export interface DatasetSchema {
  /** The names of the dataset's timelines. */
  timelines: string[];

  /** The matching entities in path order. */
  entities: EntitySchema[];

  /** How many matching entities got left out because of `maxEntities`. */
  omittedEntities: number;
  /** @deprecated Since 0.43.0. Use `omittedEntities` instead. */
  "omitted_entities": number;

  /** The ids of the dataset's assets, which {@link WebViewer.getDatasetAssetsSchema} describes. */
  assetIds: string[];
  /** @deprecated Since 0.43.0. Use `assetIds` instead. */
  "asset_ids": string[];
}

/**
 * An asset of a dataset: static data shared by its segments, such as a robot's meshes.
 *
 * @category Schemas and transform graphs
 */
export interface DatasetAssetSchema {
  /** The asset's id, which is its segment id in the dataset's asset dataset. */
  assetId: string;
  /** @deprecated Since 0.43.0. Use `assetId` instead. */
  "asset_id": string;

  /** The matching entities in path order. */
  entities: EntitySchema[];

  /** How many matching entities of this asset got left out because of `maxEntities`. */
  omittedEntities: number;
  /** @deprecated Since 0.43.0. Use `omittedEntities` instead. */
  "omitted_entities": number;
}

/**
 * A column of a table, as {@link WebViewer.getTableSchema} reports it.
 *
 * @category Schemas and transform graphs
 */
export interface TableColumnSchema {
  /** The Arrow field name, which table blueprints use, e.g. `rerun_segment_id`. */
  name: string;

  /** The name in the table's header. */
  displayName: string;
  /** @deprecated Since 0.43.0. Use `displayName` instead. */
  "display_name": string;

  /** Arrow datatype of the column, e.g. `Utf8`. */
  datatype: string;
}

/**
 * What {@link WebViewer.takeScreenshot} captures.
 *
 * @category Screenshots
 */
export interface ScreenshotOptions {
  /** The view to capture, as a `viewId` from {@link WebViewer.getState}. If omitted, the whole viewer. */
  viewId?: Uuid;
  /** @deprecated Since 0.43.0. Use `viewId` instead. */
  "view_id"?: Uuid;

  /** Longest side of the image, in pixels. A larger screenshot is scaled down to fit. If omitted, full resolution. */
  maxSize?: number;
  /** @deprecated Since 0.43.0. Use `maxSize` instead. */
  "max_size"?: number;
}

/**
 * A rectangle in the viewer, in logical points from its top-left corner.
 *
 * @category Viewer UI
 */
export interface ScreenRect {
  /** Distance from the left edge of the viewer to the left edge of the rectangle. */
  x: number;

  /** Distance from the top edge of the viewer to the top edge of the rectangle. */
  y: number;

  /** Must be positive. */
  w: number;

  /** Must be positive. */
  h: number;
}

/**
 * A registered view type and its discovery metadata.
 *
 * @category Blueprints
 */
export interface ViewerViewType {
  /** Exact identifier to use in a blueprint. */
  classIdentifier: string;
  displayName: string;
  description: string;
  keywords: string[];
}

/**
 * The recording or server that a command acts on.
 *
 * @category Command palette
 */
export interface CommandTarget {
  /** The recording for a `recording` command, as a store id. If omitted, the active recording. */
  recording?: RecordingStoreId;

  /** The server for a `server` command, e.g. `rerun+http://127.0.0.1:51234`. If omitted, the selected server. */
  serverOrigin?: string;
  /** @deprecated Since 0.43.0. Use `serverOrigin` instead. */
  "server_origin"?: string;
}

/**
 * Which commands {@link WebViewer.listCommands} lists.
 *
 * @category Command palette
 */
export interface ListCommandsOptions extends CommandTarget {
  /** Only these commands, by id, in this order. If omitted, every command, sorted by id. */
  ids?: string[];

  /** Include commands that cannot run right now. Commands named in `ids` are always included. */
  includeUnavailable?: boolean;
  /** @deprecated Since 0.43.0. Use `includeUnavailable` instead. */
  "include_unavailable"?: boolean;
}

/**
 * How {@link WebViewer.runCommand} runs a command.
 *
 * @category Command palette
 */
export interface RunCommandOptions extends CommandTarget {
  /** Allow a command that opens a native modal, which blocks the viewer until a person closes it. */
  allowBlockingNativeModal?: boolean;
  /** @deprecated Since 0.43.0. Use `allowBlockingNativeModal` instead. */
  "allow_blocking_native_modal"?: boolean;
}

/**
 * What kind of thing a {@link ViewerCommand} acts on.
 *
 * @category Command palette
 */
export type CommandScope = "global" | "recording" | "server" | "table";

/**
 * A command palette command, as {@link WebViewer.listCommands} describes it.
 *
 * @category Command palette
 */
export interface ViewerCommand {
  /** The id for {@link WebViewer.runCommand}. */
  id: string;

  /** The name shown in the palette. */
  title: string;

  /** What the command does. */
  description: string;

  /** What kind of thing it acts on. */
  scope: CommandScope;

  /** Keyboard shortcuts as the viewer shows them, e.g. `⌘K`. Primary first. */
  shortcuts: string[];

  /** Whether {@link WebViewer.runCommand} would run it now. */
  available: boolean;

  /** Whether it opens a native modal, which blocks the viewer until a person closes it. */
  blockingNativeModal: boolean;
  /** @deprecated Since 0.43.0. Use `blockingNativeModal` instead. */
  "blocking_native_modal": boolean;

  /** Whether it discards data, blueprint edits, a server, or the viewer itself. */
  destructive: boolean;

  /** The store id, server origin, or table within `scope` that it would act on now, if any. */
  target?: string;
}

/**
 * Whose blueprint {@link WebViewer.getBlueprint} reads, or {@link WebViewer.setBlueprint} writes.
 *
 * A recording's blueprint has its layout, views, their properties, and overrides.
 * Every recording of the same application shares one.
 * A table's blueprint has its row filters, layout, and column settings.
 *
 * @category Blueprints
 */
export type BlueprintTarget =
  | {
      /** A recording's blueprint. */
      kind: "recording";

      /** The recording, as a store id. If omitted, the active recording. */
      recording?: RecordingStoreId;
    }
  | {
      /** A table's blueprint. */
      kind: "table";

      /**
       * A dataset or table `url` from the `servers` of {@link WebViewer.getState},
       * or a server's `origin` for its list of entries. If omitted, the table on screen.
       */
      tableUrl?: string;
      /** @deprecated Since 0.43.0. Use `tableUrl` instead. */
      "table_url"?: string;
    };

/**
 * A whole blueprint, keyed by blueprint entity path, then archetype, then field.
 * See [Blueprints](https://rerun.io/docs/visualize/inspect-recordings#recording-layout-and-blueprints).
 *
 * A field with one instance holds its [component value](./component-values.md) directly.
 * A field with several instances holds an array; cleared fields are omitted.
 *
 * ```json
 * { "/table": { "TableBlueprint": { "layout": "Cards" } } }
 * ```
 *
 * @document ./component-values.md
 * @category Blueprints
 */
export type BlueprintJson = Record<string, Record<string, Record<string, unknown>>>;

/**
 * The blueprint that {@link WebViewer.setBlueprint} wrote.
 *
 * @category Blueprints
 */
export interface BlueprintRef {
  /** The blueprint store. */
  blueprintId: BlueprintStoreId;
  /** @deprecated Since 0.43.0. Use `blueprintId` instead. */
  "blueprint_id": BlueprintStoreId;

  /** The recording whose blueprint it is, as a store id, if it is a recording's. */
  recording?: RecordingStoreId;

  /** The table whose blueprint it is, if it is a table's that has a URL. */
  tableUrl?: string;
  /** @deprecated Since 0.43.0. Use `tableUrl` instead. */
  "table_url"?: string;
}

/**
 * A blueprint that {@link WebViewer.getBlueprint} read.
 *
 * @category Blueprints
 */
export interface Blueprint extends BlueprintRef {
  /** The whole blueprint. */
  blueprint: BlueprintJson;
}

/**
 * Which transform frames and edges {@link WebViewer.getTransformGraph} includes.
 *
 * @category Schemas and transform graphs
 */
export interface TransformGraphOptions {
  /** The recording, as a store id. If omitted, the active recording. */
  recording?: RecordingStoreId;

  /** Frames derived from entity paths, explicitly named frames, or both. Defaults to `all`. */
  frameFilter?: "entity_path" | "named" | "all";
  /** @deprecated Since 0.43.0. Use `frameFilter` instead. */
  "frame_filter"?: "entity_path" | "named" | "all";

  /** Static edges, temporal edges, or both. Defaults to `all`. */
  edgeFilter?: "static" | "temporal" | "all";
  /** @deprecated Since 0.43.0. Use `edgeFilter` instead. */
  "edge_filter"?: "static" | "temporal" | "all";

  /** Include affine matrices and pinhole intrinsics, resolutions, and camera axes. */
  includeTransforms?: boolean;
  /** @deprecated Since 0.43.0. Use `includeTransforms` instead. */
  "include_transforms"?: boolean;
}

/**
 * A recording's transform graph at its time cursor.
 *
 * @category Schemas and transform graphs
 */
export interface TransformGraph {
  /** The recording that was queried, as a store id. */
  recording: RecordingStoreId;

  /**
   * The query, options, missing chunks, frames, and edges, as the viewer reports them.
   *
   * Integers follow the same [safe integer range rule](./component-values.md#integers) as component values.
   */
  graph: Record<string, unknown>;
}

/** The public {@link ViewerTimeline} of a timeline in a viewer control response. */
function timelineOf(timeline: ProtoViewerTimeline): ViewerTimeline {
  return withLegacyFields({
    name: timeline.timeline?.name ?? "",
    timeType: timeTypeOf(timeline.timeType),
    timeRange: timeline.timeRange && {
      start: timeline.timeRange.start,
      end: timeline.timeRange.end,
    },
    currentTime: timeline.currentTime?.time,
  });
}

/** The public {@link EntitySchema} of an entity in a schema response. */
function entitySchemaOf(entity: RecordingEntitySchema): EntitySchema {
  return withLegacyFields({
    entityPath: entity.entityPath,
    components: entity.components.map((component) => ({
      component: component.component,
      archetype: component.archetype,
      componentType: component.componentType,
      datatype: component.datatype,
      hasStatic: component.hasStatic ?? false,
    })),
  });
}

/** The request fields for `options`, shared by every schema operation. */
function schemaRequestOf({ entityPath, maxEntities, pathsOnly }: SchemaOptions) {
  return { entityPath, maxEntities, pathsOnly };
}

/** The public {@link ViewerCommand} of a command in a viewer control response. */
function viewerCommandOf(command: ProtoViewerCommand): ViewerCommand {
  return withLegacyFields({
    id: command.id,
    title: command.title,
    description: command.description,
    scope: command.scope as CommandScope,
    shortcuts: command.shortcuts,
    available: command.available,
    blockingNativeModal: command.blockingNativeModal,
    destructive: command.destructive,
    target: command.target,
  });
}

/** The `target` of a close request. */
function closeTargetOf(target: CloseTarget) {
  if (target === "current") {
    return { case: "current" as const, value: true };
  }
  if (target === "all") {
    return { case: "all" as const, value: true };
  }
  if (typeof target === "string" || Array.isArray(target)) {
    return { case: "urls" as const, value: { urls: Array.isArray(target) ? target : [target] } };
  }
  // Plain JavaScript callers are not type-checked, and guessing here could close everything.
  if (typeof target === "object" && target !== null && "storeIds" in target) {
    return { case: "storeIds" as const, value: { storeIds: target.storeIds } };
  }
  throw new Error('close expects URLs, `{ storeIds }`, `"current"`, or `"all"`');
}

/** The `target` of a blueprint request. */
function blueprintTargetOf(target: BlueprintTarget) {
  return target.kind === "recording"
    ? { case: "recording" as const, value: { storeId: target.recording } }
    : { case: "table" as const, value: { tableUrl: target.tableUrl } };
}

const FRAME_FILTERS = {
  "entity_path": GetTransformGraphRequestFrameFilter.ENTITY_PATH,
  named: GetTransformGraphRequestFrameFilter.NAMED,
  all: GetTransformGraphRequestFrameFilter.ALL,
} as const;

const EDGE_FILTERS = {
  static: GetTransformGraphRequestEdgeFilter.STATIC,
  temporal: GetTransformGraphRequestEdgeFilter.TEMPORAL,
  all: GetTransformGraphRequestEdgeFilter.ALL,
} as const;

/**
 * Where to move the time cursor to, for {@link WebViewer.setTime}, and on which recording and timeline.
 *
 * Set at most one of `sequence`, `durationNanos`, and `timestampNanos`.
 * Without any of them, the cursor stays where it is on the timeline,
 * so you can switch timelines, or play or pause, on their own.
 *
 * @category Timelines and playback
 */
export type SetTimeOptions = SetTimeTarget &
  (
    | TimeValue
    | {
        sequence?: never;
        durationNanos?: never;
        timestampNanos?: never;
        "duration_nanos"?: never;
        "timestamp_nanos"?: never;
      }
  );

/**
 * The time and visualizer instruction for {@link ViewContext.latestAt}.
 *
 * Set at most one of `sequence`, `durationNanos`, and `timestampNanos`.
 * If omitted, the query reads at the cursor.
 *
 * @category Viewer state and diagnostics
 */
export type LatestAtOptions = {
  /** Apply this instruction's mappings, overrides, and annotation context for the entity in this view. */
  visualizerInstructionId?: Uuid;
  /** The timeline to read on. If omitted, the viewer uses its active timeline. */
  timeline?: string;
} & (
  | { sequence?: IntegerInput; durationNanos?: never; timestampNanos?: never }
  | { sequence?: never; durationNanos?: IntegerInput; timestampNanos?: never }
  | { sequence?: never; durationNanos?: never; timestampNanos?: IntegerInput }
);

/**
 * The recording and timeline that {@link WebViewer.setTime} acts on.
 *
 * @category Timelines and playback
 */
export interface SetTimeTarget {
  /** The timeline to seek on. If omitted, the viewer uses its active timeline. */
  timeline?: string;

  /**
   * Whether to pause, play, or follow the latest data. If omitted, playback continues as it was.
   *
   * Following moves the cursor to the latest data, so it cannot be combined with a time.
   */
  playState?: PlayState;
  /** @deprecated Since 0.43.0. Use `playState` instead. */
  "play_state"?: PlayState;

  /** The recording to seek, as a store id from {@link WebViewer.getState}. If omitted, the active recording. */
  recording?: RecordingStoreId;
}

/** @inline */
type IntegerInput = number | bigint | string;

/**
 * A time on a timeline, as exactly one of a sequence index, a duration, or a timestamp.
 *
 * Use a safe integer `number`, a `bigint`, or a decimal integer string.
 *
 * @category Timelines and playback
 */
export type TimeValue =
  | {
      /** A sequence index. */
      sequence: IntegerInput;
      durationNanos?: never;
      timestampNanos?: never;
      /** @deprecated Since 0.43.0. Use `durationNanos` instead. */
      "duration_nanos"?: never;
      /** @deprecated Since 0.43.0. Use `timestampNanos` instead. */
      "timestamp_nanos"?: never;
    }
  | {
      sequence?: never;
      /** A duration, in nanoseconds. */
      durationNanos: IntegerInput;
      timestampNanos?: never;
      /** @deprecated Since 0.43.0. Use `durationNanos` instead. */
      "duration_nanos"?: IntegerInput;
      /** @deprecated Since 0.43.0. Use `timestampNanos` instead. */
      "timestamp_nanos"?: never;
    }
  | {
      sequence?: never;
      durationNanos?: never;
      /**
       * A timestamp, in nanoseconds since the Unix epoch.
       *
       * For nanosecond timestamps, use a `bigint` or a decimal string to preserve precision.
       */
      timestampNanos: IntegerInput;
      /** @deprecated Since 0.43.0. Use `durationNanos` instead. */
      "duration_nanos"?: never;
      /** @deprecated Since 0.43.0. Use `timestampNanos` instead. */
      "timestamp_nanos"?: IntegerInput;
    }
  | {
      sequence?: never;
      durationNanos?: IntegerInput;
      timestampNanos?: never;
      /** @deprecated Since 0.43.0. Use `durationNanos` instead. */
      "duration_nanos": IntegerInput;
      /** @deprecated Since 0.43.0. Use `timestampNanos` instead. */
      "timestamp_nanos"?: never;
    }
  | {
      sequence?: never;
      durationNanos?: never;
      timestampNanos?: IntegerInput;
      /** @deprecated Since 0.43.0. Use `durationNanos` instead. */
      "duration_nanos"?: never;
      /** @deprecated Since 0.43.0. Use `timestampNanos` instead. */
      "timestamp_nanos": IntegerInput;
    };

/**
 * Why an operation of the viewer's control API failed, as a gRPC status code.
 *
 * @category Viewer state and diagnostics
 */
export type ViewerControlErrorCode =
  | "INVALID_ARGUMENT"
  | "NOT_FOUND"
  | "FAILED_PRECONDITION"
  | "INTERNAL";

/**
 * A failed operation of the viewer's control API, such as {@link WebViewer.setTime}.
 *
 * @category Viewer state and diagnostics
 */
export class ViewerControlError extends Error {
  override name = "ViewerControlError";

  /** Why the operation failed. */
  readonly code: ViewerControlErrorCode;

  constructor(code: ViewerControlErrorCode, message: string) {
    super(message);
    this.code = code;
  }
}

/** An operation of the viewer's control protocol, e.g. `"getState"`. */
type Operation = NonNullable<ViewerControlRequest["kind"]["case"]>;

/** The request of the operation `K`. */
type OperationRequest<K extends Operation> = Extract<
  NonNullable<MessageInitShape<typeof ViewerControlRequestSchema>["kind"]>,
  { case: K }
>["value"];

/** The response of the operation `K`. */
type OperationResponse<K extends Operation> = Extract<
  ViewerControlResponse["kind"],
  { case: K }
>["value"];

/** The time that `options` seeks to, in the timeline's own unit, if any. */
function timeOf(options: SetTimeOptions | LatestAtOptions, operation: string): bigint | undefined {
  // The type allows only one, but plain JavaScript callers are not type-checked.
  const values = [options.sequence, options.durationNanos, options.timestampNanos].filter(
    (value) => value !== undefined,
  );
  if (1 < values.length) {
    throw new Error(
      `${operation} expects at most one of \`sequence\`, \`durationNanos\`, and \`timestampNanos\``,
    );
  }
  const [value] = values;
  if (value === undefined) {
    return undefined;
  }
  return integerInput(value, "int64", `${operation} time`);
}

function integerInput(value: IntegerInput, kind: "int64" | "uint64", field: string): bigint {
  if (
    (typeof value === "number" && !Number.isSafeInteger(value)) ||
    (typeof value === "string" && !/^-?[0-9]+$/.test(value))
  ) {
    throw new Error(
      `${field} expects a safe integer, bigint, or decimal integer string, got ${value}`,
    );
  }
  const integer = BigInt(value);
  const bounded = kind === "int64" ? BigInt.asIntN(64, integer) : BigInt.asUintN(64, integer);
  if (integer !== bounded) {
    throw new RangeError(`${field} is outside the ${kind} range: ${value}`);
  }
  return integer;
}

/**
 * Carries control requests to a viewer and returns responses and viewer events.
 *
 * Requests and responses are the `ViewerControlRequest` and `ViewerControlResponse` messages of `viewer_control.proto`,
 * as generated by protobuf-es.
 *
 * @category Viewer setup
 */
export interface ViewerControlTransport {
  /**
   * Runs one operation in the viewer.
   *
   * Rejects with a {@link ViewerControlError} if the operation fails.
   */
  call(request: ViewerControlRequest): Promise<ViewerControlResponse>;

  /** Deliver future viewer events until the returned function is called. */
  subscribe(callback: (event: ViewerEvent) => void): () => void;
}

export function viewerEventFromJson(value: unknown): ViewerEvent {
  return withLegacyFields(camelCaseKeys(value)) as ViewerEvent;
}

const LOCAL_EVENTS = {
  fullscreen: true,
  ready: true,
} satisfies Record<keyof LocalEvents, true>;

interface EventRegistration {
  once: boolean;
  stop: () => void;
}

/**
 * Events without a payload call listeners with no arguments, not a single `undefined`.
 * @inline
 */
type EventArgs<K extends keyof WebViewerEvents> = WebViewerEvents[K] extends void
  ? []
  : [WebViewerEvents[K]];

/**
 * The event name `K` determines which arguments the callback receives.
 * @inline
 */
type EventCallback<K extends keyof WebViewerEvents> = (...args: EventArgs<K>) => void;

/** Registrations for one event, keyed by function identity so `on`, `once`, and `off` share the same entry. */
type EventListeners<K extends keyof WebViewerEvents> = Map<EventCallback<K>, EventRegistration>;

/**
 * The methods that read or drive a viewer, such as {@link ViewerControls.getState} and {@link ViewerControls.setTime}.
 *
 * All controls support {@link ViewerEvent} through a shared transport subscription.
 * {@link WebViewer} also emits {@link LocalEvents} (`ready` and `fullscreen`) without using the transport.
 *
 * @typeParam AdditionalEvents - Names of the local events the subclass emits. Defaults to none.
 *
 * @category Viewer setup
 */
export class ViewerControls<AdditionalEvents extends keyof LocalEvents = never> {
  #listeners: { [K in keyof WebViewerEvents]?: EventListeners<K> } = Object.create(null);
  #transport: ViewerControlTransport;
  #unsubscribe?: () => void;
  #subscribing = false;

  /** @param transport How the operations get to the viewer. */
  constructor(transport: ViewerControlTransport) {
    this.#transport = transport;
  }

  /**
   * Register a listener. Call the returned function to remove it.
   * Registering the same callback for the same event does not add a second listener.
   *
   * @group Handle events and selection
   */
  on<K extends ViewerEvent["type"] | AdditionalEvents>(
    event: K,
    callback: EventCallback<K>,
  ): () => void {
    return this.#listen(event, callback, false);
  }

  /**
   * Register a listener for the next event only. Call the returned function to cancel it.
   *
   * @group Handle events and selection
   */
  once<K extends ViewerEvent["type"] | AdditionalEvents>(
    event: K,
    callback: EventCallback<K>,
  ): () => void {
    return this.#listen(event, callback, true);
  }

  #listen<K extends ViewerEvent["type"] | AdditionalEvents>(
    event: K,
    callback: EventCallback<K>,
    once: boolean,
  ) {
    const callbacks: EventListeners<K> = (this.#listeners[event] ??= new Map());

    // Registering the same callback again switches between `on` and `once` in place.
    const existing = callbacks.get(callback);
    if (existing) {
      existing.once = once;
      return existing.stop;
    }

    const stop = () => {
      // An old unsubscribe function must not remove a later registration of the same callback.
      if (callbacks.get(callback)?.stop !== stop) return;

      callbacks.delete(callback);
      if (callbacks.size === 0) {
        delete this.#listeners[event];

        if (!this.#needsTransportSubscription()) {
          const unsubscribe = this.#unsubscribe;
          this.#unsubscribe = undefined;
          unsubscribe?.();
        }
      }
    };

    // Install the listener first: the transport may emit before `subscribe` returns.
    callbacks.set(callback, { once, stop });

    if (!this.#unsubscribe && !this.#subscribing && this.#needsTransportSubscription()) {
      // A callback that adds another listener must not start a second subscription.
      this.#subscribing = true;
      try {
        const unsubscribe = this.#transport.subscribe((event) =>
          this.dispatchEvent(event.type, event),
        );

        // A synchronous event may already have consumed the last `once` listener.
        if (this.#needsTransportSubscription()) {
          this.#unsubscribe = unsubscribe;
        } else {
          unsubscribe();
        }
      } catch (error) {
        stop();
        throw error;
      } finally {
        this.#subscribing = false;
      }
    }

    return stop;
  }

  #needsTransportSubscription(): boolean {
    for (const name in this.#listeners) {
      if (!Object.prototype.hasOwnProperty.call(LOCAL_EVENTS, name)) return true;
    }
    return false;
  }

  /**
   * Remove the same function instance passed to `on` or `once`.
   *
   * @group Handle events and selection
   */
  off<K extends ViewerEvent["type"] | AdditionalEvents>(
    event: K,
    callback: EventCallback<K>,
  ): void {
    const registration = this.#listeners[event]?.get(callback);
    if (registration) {
      registration.stop();
    } else {
      console.warn(
        "Attempted to call `off` with an unregistered callback. Are you passing in the same function instance?",
      );
    }
  }

  /** @hidden */
  protected dispatchEvent<K extends ViewerEvent["type"] | AdditionalEvents>(
    event: K,
    ...args: EventArgs<K>
  ): void {
    const callbacks = this.#listeners[event];
    if (!callbacks) return;

    // Snapshot the registrations so listeners added during dispatch wait for the next event.
    for (const [callback, registration] of Array.from(callbacks)) {
      // An earlier callback may have removed or replaced this registration.
      if (callbacks.get(callback) !== registration) continue;

      // Unsubscribe before calling the listener in case it triggers the same event again.
      if (registration.once) registration.stop();

      try {
        callback(...args);
      } catch (error) {
        // A failing listener must not prevent the others from receiving the event.
        queueMicrotask(() => {
          throw error;
        });
      }
    }
  }

  /**
   * What the viewer currently shows.
   *
   * Covers the active recording, every open recording with its timelines, their time ranges and
   * its time cursor, and every view of the current blueprint with the warnings and errors it reports.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Inspect viewer state
   */
  async getState(): Promise<ViewerState> {
    return viewerStateOf(await this.#viewerControl("getState", {}));
  }

  /**
   * Returns a context for the view identified by `viewId`.
   *
   * Get the ids of the views from {@link WebViewer.getState}.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Inspect viewer state
   */
  viewContext(viewId: Uuid): ViewContext {
    return new ViewContext(viewId, (request) => this.#viewerControl("queryViewLatestAt", request));
  }

  /**
   * What the user has selected: entities or instances of them, components, views, containers, and recordings.
   *
   * Other things the user can select, such as servers and catalog entries, are left out.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Handle events and selection
   */
  async getSelection(): Promise<Selection> {
    return selectionOf(await this.#viewerControl("getSelection", {}));
  }

  /**
   * Move the time cursor, switch the active timeline, or play, pause, or follow the latest data.
   *
   * ```ts
   * await viewer.setTime({ timeline: "frame", sequence: 42, playState: "playing" });
   * ```
   *
   * A named timeline can be selected and sought before its data arrives.
   * Rejects with `INVALID_ARGUMENT` if the target is not open or following is combined with a time.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Control playback
   */
  async setTime(options: SetTimeOptions): Promise<void> {
    options = normalizeOptions(options);
    const time = timeOf(options, "setTime");
    await this.#viewerControl("setTimeCursor", {
      storeId: options.recording,
      timeline: options.timeline === undefined ? undefined : { name: options.timeline },
      time: time === undefined ? undefined : { time },
      playState: playStateToProto(options.playState),
    });
  }

  /**
   * Where the viewer is: a recording, a catalog entry, the settings, …
   *
   * Pass it to {@link WebViewer.setLocation} to come back to it later.
   * This is a Viewer URL, not the address of the web page.
   * A recording is reported as `about:recording?app_id=…&recording_id=…`.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Navigate the viewer
   */
  async getLocation(): Promise<string> {
    return (await this.#viewerControl("getLocation", {})).location;
  }

  /**
   * Show a location the viewer already has open.
   *
   * Takes a location from {@link WebViewer.getLocation}, or the `location` of a recording from {@link WebViewer.getState}.
   * This only navigates, and never loads anything: use {@link WebViewer.open} for that.
   *
   * Rejects with a {@link ViewerControlError} with the code `NOT_FOUND` if the viewer does not have it open,
   * and `INVALID_ARGUMENT` if it is not a location.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Navigate the viewer
   */
  async setLocation(location: string): Promise<void> {
    await this.#viewerControl("setLocation", { location });
  }

  /**
   * Open URLs: recording or blueprint files, `rerun://` dataset URIs, server or catalog URLs,
   * or links into a recording.
   *
   * A recording it opens becomes the active recording, unless `navigate` is `false`.
   * A location the viewer already has open is not loaded again, only shown.
   * Resolves once the initial load is done, or after about ten seconds, whichever comes first.
   *
   * ```ts
   * const { storeIds } = await viewer.open("https://app.rerun.io/version/0.39.0/examples/dna.rrd");
   * ```
   *
   * Rejects with a {@link ViewerControlError} with the code `NOT_FOUND` for an `about:recording` URL of a recording that is not loaded.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Load and save data
   */
  async open(urls: string | string[], options: OpenOptions = {}): Promise<OpenResult> {
    options = normalizeOptions(options);
    const responses = await Promise.all(
      (Array.isArray(urls) ? urls : [urls]).map((url) =>
        this.#viewerControl("open", { url, navigate: options.navigate }),
      ),
    );
    return withLegacyFields({
      storeIds: responses.flatMap((response) => response.storeIds as RecordingStoreId[]),
      loading: responses.flatMap((response) => response.loading),
    });
  }

  /**
   * Close recordings, and return the store ids of the ones that were closed.
   *
   * Closing by URL also stops loading from it.
   * This only removes recordings from the viewer: unsaved blueprint edits are lost.
   *
   * ```ts
   * await viewer.close("https://app.rerun.io/version/0.39.0/examples/dna.rrd");
   * await viewer.close("all");
   * ```
   *
   * Rejects with a {@link ViewerControlError} with the code `NOT_FOUND` if a recording is not open,
   * or nothing is loaded from a URL. Then nothing is closed.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Load and save data
   */
  async close(target: CloseTarget): Promise<StoreId[]> {
    target = normalizeOptions(target);
    const { closed } = await this.#viewerControl("close", { target: closeTargetOf(target) });
    return closed as StoreId[];
  }

  /**
   * The viewer's recent log messages, `INFO` and above, oldest first.
   *
   * Pass the last sequence as a `bigint`, safe integer `number`, or decimal string to get only newer entries.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Inspect viewer state
   */
  async getLogs(afterSequence?: IntegerInput): Promise<ViewerLogEntry[]> {
    const { entries } = await this.#viewerControl("getLogs", {
      afterSequence:
        afterSequence === undefined
          ? undefined
          : integerInput(afterSequence, "uint64", "afterSequence"),
    });
    return entries.map(({ sequence, level, target, message }) => ({
      sequence,
      level: level as ViewerLogLevel,
      target,
      message,
    }));
  }

  /**
   * A recording's timelines, entities, and the components logged on them.
   *
   * Use `pathsOnly` to see the shape of a large recording,
   * then `entityPath` for the components of the entities that matter.
   *
   * Rejects with a {@link ViewerControlError} with the code `NOT_FOUND` if the recording is not open,
   * or nothing in it is at or below `entityPath`.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Inspect schemas and transform graphs
   */
  async getRecordingSchema(options: RecordingSchemaOptions = {}): Promise<RecordingSchema> {
    options = normalizeOptions(options);
    const response = await this.#viewerControl("getRecordingSchema", {
      storeId: options.recording,
      entityPath: options.entityPath,
      maxEntities: options.maxEntities,
      withArchetypes: false,
      withComponents: !options.pathsOnly,
    });
    return withLegacyFields({
      recording: response.storeId as RecordingStoreId,
      timelines: response.timelines.map(timelineOf),
      entities: response.entities.map(entitySchemaOf),
      omittedEntities: response.omittedEntities,
    });
  }

  /**
   * The entities of a dataset's segments on a server, and the components logged on them.
   *
   * Nothing is opened or loaded.
   *
   * Rejects with a {@link ViewerControlError} with the code `FAILED_PRECONDITION` if no `datasetUrl` is given
   * and no dataset is on screen, and `NOT_FOUND` if the viewer does not know the dataset.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Inspect schemas and transform graphs
   */
  async getDatasetSchema(options: DatasetSchemaOptions = {}): Promise<DatasetSchema> {
    options = normalizeOptions(options);
    const response = await this.#viewerControl("getDatasetSchema", {
      datasetUrl: options.datasetUrl,
      ...schemaRequestOf(options),
    });
    return withLegacyFields({
      timelines: response.timelines,
      entities: response.entities.map(entitySchemaOf),
      omittedEntities: response.omittedEntities,
      assetIds: response.assetIds,
    });
  }

  /**
   * The assets of a dataset on a server, and the entities logged in each.
   *
   * Rejects like {@link WebViewer.getDatasetSchema}.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Inspect schemas and transform graphs
   */
  async getDatasetAssetsSchema(options: DatasetSchemaOptions = {}): Promise<DatasetAssetSchema[]> {
    options = normalizeOptions(options);
    const { assets } = await this.#viewerControl("getDatasetAssetsSchema", {
      datasetUrl: options.datasetUrl,
      ...schemaRequestOf(options),
    });
    return assets.map((asset) =>
      withLegacyFields({
        assetId: asset.assetId,
        entities: asset.entities.map(entitySchemaOf),
        omittedEntities: asset.omittedEntities,
      }),
    );
  }

  /**
   * A table's columns in display order, hidden ones included.
   *
   * Takes a dataset or table `url` from the `servers` of {@link WebViewer.getState}.
   * If omitted, the table on screen.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Inspect schemas and transform graphs
   */
  async getTableSchema(tableUrl?: string): Promise<TableColumnSchema[]> {
    const { columns } = await this.#viewerControl("getTableSchema", { tableUrl });
    return columns.map(({ name, displayName, datatype }) =>
      withLegacyFields({
        name,
        displayName,
        datatype,
      }),
    );
  }

  /**
   * Read a blueprint.
   *
   * If `target` is omitted, reads the blueprint of what is on screen.
   * A recording or table without a blueprint gets a default one.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Edit blueprints
   */
  async getBlueprint(target?: BlueprintTarget): Promise<Blueprint> {
    target = normalizeOptions(target);
    const response = await this.#viewerControl("getBlueprint", {
      target: target === undefined ? undefined : blueprintTargetOf(target),
    });
    return withLegacyFields({
      blueprintId: response.blueprintId as BlueprintStoreId,
      blueprint: parseExactJson(response.json) as BlueprintJson,
      recording: response.storeId as RecordingStoreId,
      tableUrl: response.tableUrl,
    });
  }

  /**
   * Replace a whole blueprint, in the form {@link WebViewer.getBlueprint} reads it.
   *
   * Anything the blueprint leaves out is cleared, so read it first, and change what you need.
   *
   * Rejects with a {@link ViewerControlError} with the code `INVALID_ARGUMENT` that says where the blueprint is wrong.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Edit blueprints
   */
  async setBlueprint(blueprint: BlueprintJson, target: BlueprintTarget): Promise<BlueprintRef> {
    target = normalizeOptions(target);
    const response = await this.#viewerControl("setBlueprint", {
      json: stringifyExactJson(blueprint),
      target: blueprintTargetOf(target),
    });
    return withLegacyFields({
      blueprintId: response.blueprintId as BlueprintStoreId,
      recording: response.storeId as RecordingStoreId,
      tableUrl: response.tableUrl,
    });
  }

  /**
   * A recording's transform graph at its time cursor: its frames, and the edges between them.
   * See [Transforms and coordinate frames](https://rerun.io/docs/data-model/transforms).
   *
   * This API is experimental, and may change between releases.
   *
   * @group Inspect schemas and transform graphs
   */
  async getTransformGraph(options: TransformGraphOptions = {}): Promise<TransformGraph> {
    options = normalizeOptions(options);
    const response = await this.#viewerControl("getTransformGraph", {
      storeId: options.recording,
      frameFilter: options.frameFilter && FRAME_FILTERS[options.frameFilter],
      edgeFilter: options.edgeFilter && EDGE_FILTERS[options.edgeFilter],
      includeTransforms: options.includeTransforms,
    });
    return {
      recording: response.storeId as RecordingStoreId,
      graph: parseExactJson(response.json) as Record<string, unknown>,
    };
  }

  /**
   * Take a screenshot of the viewer, or of one of its views, as a PNG.
   *
   * Rejects with a {@link ViewerControlError} with the code `INVALID_ARGUMENT` if `viewId` is not a UUID,
   * `NOT_FOUND` if no such view is visible, and `FAILED_PRECONDITION` if the view is too small to capture.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Take screenshots
   */
  async takeScreenshot(options: ScreenshotOptions = {}): Promise<Uint8Array> {
    options = normalizeOptions(options);
    const { png } = await this.#viewerControl("saveScreenshot", {
      viewId: options.viewId,
      maxSize: options.maxSize,
    });
    if (png === undefined) {
      throw new Error("Expected the screenshot as a PNG");
    }
    return png;
  }

  /**
   * Draw a pulsing outline around a rectangle, to point the user at something.
   *
   * It pulses until the user clicks. Pass `null` to dismiss it.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Control the viewer UI
   */
  async highlightRect(rect: ScreenRect | null, label?: string): Promise<void> {
    await this.#viewerControl("highlightRect", { rect: rect ?? undefined, label });
  }

  /**
   * The command palette commands, sorted by id, or the ones named in `ids`, in that order.
   *
   * Rejects with a {@link ViewerControlError} with the code `NOT_FOUND` if an id in `ids` is unknown.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Run commands
   */
  async listCommands(options: ListCommandsOptions = {}): Promise<ViewerCommand[]> {
    options = normalizeOptions(options);
    const target = { storeId: options.recording, serverOrigin: options.serverOrigin };
    const ids =
      options.ids ??
      (
        await this.#viewerControl("listCommands", {
          includeUnavailable: options.includeUnavailable,
          ...target,
        })
      ).commands.map(({ id }) => id);
    const { commands } = await this.#viewerControl("describeCommands", { ids, ...target });
    return commands.map(viewerCommandOf);
  }

  /**
   * List supported view types before choosing a class for a blueprint. No recording is required.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Edit blueprints
   */
  async listViewTypes(): Promise<ViewerViewType[]> {
    const { viewTypes } = await this.#viewerControl("listViewTypes", {});
    return viewTypes.map((view) => ({
      classIdentifier: view.classIdentifier,
      displayName: view.displayName,
      description: view.description,
      keywords: view.keywords,
    }));
  }

  /**
   * Run a command palette command by id, and return the command.
   *
   * Resolves once the command is queued, not when it is done.
   *
   * This API is experimental, and may change between releases.
   *
   * @group Run commands
   */
  async runCommand(id: string, options: RunCommandOptions = {}): Promise<ViewerCommand> {
    options = normalizeOptions(options);
    const { command } = await this.#viewerControl("runCommand", {
      id,
      storeId: options.recording,
      serverOrigin: options.serverOrigin,
      allowBlockingNativeModal: options.allowBlockingNativeModal,
    });
    if (command === undefined) {
      throw new Error("Expected the command that ran");
    }
    return viewerCommandOf(command);
  }

  /**
   * Perform one operation of the viewer's control protocol, defined by `viewer_control.proto`.
   *
   * A failed operation rejects with a {@link ViewerControlError}.
   */
  async #viewerControl<K extends Operation>(
    operation: K,
    request: OperationRequest<K>,
  ): Promise<OperationResponse<K>> {
    const kind = { case: operation, value: request } as MessageInitShape<
      typeof ViewerControlRequestSchema
    >["kind"];
    const response = await this.#transport.call(create(ViewerControlRequestSchema, { kind }));
    if (response.kind.case !== operation) {
      throw new Error(`Expected a ${operation} response, got ${response.kind.case}`);
    }
    return response.kind.value as OperationResponse<K>;
  }
}

/**
 * A handle for operations scoped to a single view.
 *
 * Get one with {@link ViewerControls.viewContext}, or use {@link WebViewerClient.view} inside blueprint HTML.
 *
 * This API is experimental, and may change between releases.
 *
 * @category Viewer state and diagnostics
 */
export class ViewContext {
  /** The ID of the view this context refers to. */
  readonly viewId: Uuid;

  #query: (
    request: MessageInitShape<typeof QueryViewLatestAtRequestSchema>,
  ) => Promise<QueryViewLatestAtResponse>;

  /** @hidden Use {@link ViewerControls.viewContext}. */
  constructor(
    viewId: Uuid,
    query: (
      request: MessageInitShape<typeof QueryViewLatestAtRequestSchema>,
    ) => Promise<QueryViewLatestAtResponse>,
  ) {
    this.viewId = viewId;
    this.#query = query;
  }

  /**
   * Reads `components` of the entity at `entityPath` in the active recording, with this view's blueprint applied.
   *
   * The view's defaults fill in components the recording doesn't have.
   * Pass `visualizerInstructionId` to apply the instruction's mappings, overrides, and annotation context.
   * The visualizer may cast mapped values to its input types.
   *
   * It reads at the time cursor unless you specify a timeline or a time:
   *
   * ```ts
   * await view.latestAt("/vehicle/speed", ["Scalars:scalars"], { timeline: "frame", sequence: 42 });
   * ```
   *
   * Name components like {@link ViewerControls.getRecordingSchema} does, e.g. `Points3D:positions`.
   * The entity doesn't need to be shown in the view.
   * Components without a value are left out of the result.
   * For rendering, request only the components you draw and reuse the result between updates.
   *
   * While the manifest is loading, an unknown timeline gives a pending result. The view and any specified instruction must already exist.
   * Rejects with `NOT_FOUND` if the view, instruction, or timeline cannot be found,
   * `FAILED_PRECONDITION` if no recording is shown,
   * and `INVALID_ARGUMENT` if the entity path or a component name is malformed.
   */
  async latestAt(
    entityPath: string,
    components: string[],
    options: LatestAtOptions = {},
  ): Promise<ViewLatestAt> {
    const time = timeOf(options, "latestAt");
    return viewLatestAtOf(
      await this.#query({
        viewId: this.viewId,
        visualizerInstructionId:
          options.visualizerInstructionId === undefined
            ? undefined
            : { uuid: options.visualizerInstructionId },
        entityPath,
        components,
        timeline: options.timeline === undefined ? undefined : { name: options.timeline },
        time: time === undefined ? undefined : { time },
      }),
    );
  }
}
