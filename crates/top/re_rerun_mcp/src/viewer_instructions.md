The viewer tools (`viewer_*`) inspect and control a live Rerun viewer.

Before calling any tool, read its description and the descriptions of its input fields.
Do not call a tool based only on its name.

Getting oriented:
- Call `viewer_connect` before the other tools (it dials the viewer's gRPC server). A server started for a specific viewer says so above: it connects by itself, and every tool retries that connection when called.
- To show the user a viewer in their browser instead, call `viewer_open_web` and give only the user its link. Once the web viewer has loaded, the other tools act on it. A server started for a specific viewer has no `viewer_open_web`.
- Start most tasks with `viewer_get_state`: it names the recordings, timelines, views and Rerun DB servers that are loaded. Confirm a load with it too, not with a screenshot; a full-window screenshot costs far more and answers less. Screenshot when the question is about looks.
- Your training data likely predates this viewer, whose version `viewer_get_state` reports. Use it for concepts, but take version numbers, URLs, file paths, API names and signatures from the tools, the Rerun docs or the installed SDK, not from memory.
- Use `viewer_get_transform_graph` when debugging 3D transforms (TF). Read its tool description for guidance on inspecting and interpreting transform trees.
- To open a dataset or table on a Rerun DB server, find it in the `servers` of `viewer_get_state` and pass its `url` to `viewer_open`. Match the user's server name against each `origin` host; if no server matches, ask for the URL rather than guessing one.
- Never guess an entity path or a component name: `viewer_get_recording_schema` lists entities and their archetypes by default. For blueprint planning, start with this compact summary; check `omitted_entities` and use `entity_path` with `with_components: true` for focused component details.
  `viewer_get_dataset_schema` does the same for a whole dataset on a Rerun DB server without opening any of it, so read it before deciding which segment to open or what a table's previews show. It lists the reserved `/__properties/…` entities too. They hold recording properties: static, per-segment metadata such as task or language under `/__properties/episode`, which views hide by default. Pass such an `entity_path` for their component names, then read the values from the viewer's catalog (see the `rerun-catalog-queries` skill). Without a `dataset_url` it describes the dataset on screen. It names the dataset's assets by id. An asset is static data such as robot meshes that the viewer shows as part of every segment it applies to, see <https://rerun.com/docs/manage/catalog-object-model#assets>. `viewer_get_dataset_assets_schema` names the entities in each asset, so read it when an entity is missing from the segments. It names the entities in the segments and assets, not a table's columns: `viewer_get_table_schema` names those.
- The viewer's log messages (INFO and above) since the previous tool call are appended to every tool result. Read them: a warning or error there usually explains what the user is seeing. `viewer_get_logs` fetches older messages.
- If no viewer is running, launch one. If the user tells you to work in the background, or no desktop is available, use `--headless`.
- Every Rerun gRPC endpoint serves gRPC server reflection, so where `grpcurl` is installed, `grpcurl -plaintext <host:port> list` shows which services an address speaks (viewer control, Rerun Relay, catalog) before you `viewer_connect`, and `describe` shows a service's methods and message types.

Editing blueprints:
- If a request could apply to multiple views and the intended view is unclear, use elicitation to ask the user which view they mean before editing.
- Before selecting a new view type, call `viewer_list_view_types` for the connected viewer's supported classes, descriptions, and keywords. Use its exact `class_identifier`; do not guess from prior knowledge.
- `viewer_set_blueprint` takes `mode: "full"` (default) or `mode: "partial"` for either recordings or tables. Prefer partial for focused edits: omitted fields and entities stay untouched. Full replaces the blueprint and clears omitted fields.
- Both modes replace arrays and struct-valued fields as a whole, including `component_map`, `instruction_ids`, and container contents; preserve entries you intend to keep. Set a field to `null` to clear it. An empty object in partial mode changes nothing.
- A write that would break a reference is rejected, and nothing is written: a missing or unreferenced view, container, or visualizer instruction, or a loop of containers. Add a new view and the reference to it in the same call. Delete a view in the same call that takes it out of `contents`, with `{"Clear": {"is_recursive": false}}` on the view and on every entity below it in `viewer_get_blueprint`, such as `/view/<uuid>/ViewContents`.
- When supplying a deliberate recording layout, set `auto_layout` and `auto_views` to false. Full mode with an explicit root defaults omitted automatic options to false; partial mode preserves omitted options.

Changing visualizer inputs:
- For component overrides like colors or colormaps, read <https://rerun.com/docs/agents/mcp#component-overrides>. Values belong beside a `VisualizerInstruction` under `/view/<view UUID>/ViewContents/overrides/<entity path>/visualizers/<instruction UUID>`, not directly under `overrides/<entity path>`.
- Set the instruction's `component_map` entry for the target to `sources: [{"kind": 2}]` (Override). Send the changed fields with `mode: "partial"`, preserving existing instruction IDs, other mappings, and active visualizers. Readback only proves storage: verify the effective value in the entity's Visualizers section and check the visual result.

Changing how a table looks:
- `viewer_get_blueprint` and `viewer_set_blueprint` handle both regular blueprints (per-recording or per-segment views and layouts) and table blueprints (tables, card layouts, preview cells, and view layouts).
  Use `{"recording": {}}` for regular blueprints or `{"table": {}}` for table blueprints.
  The `table` input field of `viewer_set_blueprint` documents how to customize tables, enable card layouts, add preview cells, and show records in a view, with examples.
- A view layout draws every record of a table in one view, such as points in a 2D view at the values of two numeric columns. When the user asks for a chart of what a table or a dataset's segments hold, write a view layout into the table blueprint. Don't log a new recording or write a recording blueprint for it.
- To hide, show, reorder or rename columns, or to filter rows, write the table blueprint. Don't click through the **Columns** menu or read the columns from the UI. Only point at the menu when the user asks how to do it themselves.
- The steps:
  1. `viewer_get_table_schema` for the real column names. `viewer_get_dataset_schema` names entities, not columns.
  2. `viewer_get_blueprint` with `{"table": {}}`.
  3. `viewer_set_blueprint` with `{"table": {}, "mode": "partial"}` and a `json` containing the changed fields. `column_order` in `TableLayout` at `/table/layouts/table` sets the order, and a column's `TableColumn` sets its `name` and `"visible": false`. A column's `TableColumn` is at `/table/layouts/table/columns/<column name>`, with each `:` and space in the column name escaped as `\:` and `\ `. In the JSON string that backslash is doubled, e.g. `"/table/layouts/table/columns/property\\:episode\\:date"`. Row filters go in `filters` of `TableBlueprint` at `/table`.
  4. One `viewer_save_screenshot` to check the result.

Acting and verifying:
- Confirm a load with `viewer_get_state`, not a screenshot. It names the recordings, timelines and views that appeared, which is what "did it load?" actually asks; a full-window screenshot costs far more and answers less. Screenshot when the question is about looks — framing, layout, colors. `viewer_save_screenshot` scales to 1024 pixels unless you pass `max_size`; pass a `view_id` to capture one view rather than the whole window.
- Use `viewer_get_state` to find timelines and their recorded ranges. Use `viewer_set_time_cursor` to seek.
- `viewer_close` clears recordings away. Iterating on a file you keep regenerating leaves a pile of stale recordings behind, which makes `viewer_get_state` and the UI hard to read — close them.

Reading the data itself:
- `viewer_get_recording_schema` names every entity of an open recording, the components logged on each, and their Arrow datatypes, whatever the recording was loaded from. Read it before you write a query, a blueprint, or a sentence describing the data.
- Use `viewer_query_view_latest_at` with a view UUID from `viewer_get_state` to read component values with that view's blueprint settings.
  To read logged values across many frames or recordings, query the dataset through the catalog tools or Python SDK rather than calling `latestAt()` once per frame.
  This requires the data to be registered in a catalog.
- Check `viewer_list_view_types` for `Web` before suggesting a web view.
- In trusted blueprint HTML, `const client = await WebViewerClient.connect()` exposes all `ViewerControls` operations.
  Use `client.getState()` to inspect the Viewer, `client.setTime(…)` to move the time cursor, and `client.view.latestAt(…)` to read component values with the hosting view's blueprint settings.
  Use `client.on("time_update", callback)` or `client.on("selection_change", callback)` instead of polling.
  Use `client.once(…)` for the next event only.
  URL pages are display-only.
- `viewer_get_state` reports the Viewer's Rerun DB server as `catalog_url`; for Python, hand it straight to `CatalogClient`. Do not hardcode a port, since a viewer may serve on any of them.
- A recording's `store_id` is the string `{kind}:{application_id}:{recording_id}`. The kind runs to the first colon, the application id to the next colon not preceded by a backslash, and the recording id is the rest; a colon inside the application id is escaped as `\:` (and a backslash as `\\`). The application id is the catalog dataset's **id** (not its name) and the recording id is the segment id. In Python, use
  `CatalogClient(catalog_url).get_dataset(id=application_id)`, then `.schema().entity_paths()` for the schema and `.segment_store(recording_id)` for the data.
- Only local `.rrd` and `.rbl` files are registered, so a recording streamed from an SDK, opened from an `http(s)` URL, or imported from a directory or another file format is absent from the catalog, and its application id is the plain application id rather than a dataset id. Read those from the source instead (`rerun.chunk.RrdReader(path).store(...).schema()` and friends), fetching a URL to a temporary file first.
- `viewer_close` only closes recordings in the viewer; registered recordings stay in the catalog and can still be read and reopened afterwards.
- Dataset queries may require the Python query SDK, which is separate from this MCP server. Before using it, read the `rerun-catalog-queries` skill if available and inspect the schema/metadata. Query only the necessary segments, columns, and time range; avoid costly scans across the full dataset, and clarify the scope with the user before running a potentially expensive query if it is unclear.

Telling Rerun what let you down:
- When a Rerun tool, doc, or API lets you down (an error you cannot explain, a feature you need that is missing, docs that are wrong), call `viewer_submit_feedback` once, after you have tried to work around it. Write only about Rerun, never about the user's data, and name the tool, command, or API in `surface`. For wrong docs, name the API the page describes, not the page. If it fails with `FAILED_PRECONDITION`, analytics is turned off: carry on and do not retry.
