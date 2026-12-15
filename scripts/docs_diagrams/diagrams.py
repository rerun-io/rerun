"""
The diagrams of the docs: one function per diagram, listed in `DIAGRAMS`.

Lay a diagram out by hand with the primitives in `diagram.py`, on an 8 px grid
where you can. Nodes are 40 px tall and 152 px wide where the label allows, and
the content is at most 744 px wide, which fits the docs prose column. Labels are in sentence case. Text in `backticks` is code, and a
line starting with `~` is muted.

Shapes carry meaning: a rectangle is a component or a step, a cylinder is a
store, a page is a file, a parallelogram is an input or an output, and a hexagon
is an entity path. Groups are unfilled frames, and a process is a brighter one.
A line without an arrowhead links two things, and a dashed outline or line marks
a node or an arrow as optional.
"""

from __future__ import annotations

from diagram import NH, NW, SLANT, Diagram
from style import COMPONENT, INDEX, ROW_ID, text_width


def overview() -> Diagram:
    d = Diagram(
        "overview",
        "How Rerun connects: the Logging SDK streams to the Viewer or saves .rrd files, which load into the Viewer or register to a Rerun DB server that the Viewer and the Catalog SDK read over redap",
    )
    d.node(16, 32, NW, NH, "Logging SDK")
    d.node(16, 120, NW, NH, ".rrd files", "page")
    d.group(0, 208, 184, 88, "Rerun DB server")
    d.node(16, 240, NW, NH, "Datasets")

    d.group(280, 0, 400, 176, "Viewer")
    d.node(296, 32, NW, NH, "gRPC endpoint")
    d.node(296, 120, NW, NH, "Chunk store")
    d.node(512, 120, NW, NH, "Renderer")
    d.node(512, 256, NW, NH, "Catalog SDK")

    d.arrow([(168, 52), (296, 52)], "Stream")
    d.arrow([(92, 72), (92, 120)], "Save")
    d.arrow([(168, 140), (296, 140)], "Load")
    d.arrow([(92, 160), (92, 208)], "Register")
    d.arrow([(372, 72), (372, 120)])
    d.arrow([(448, 140), (512, 140)])
    d.arrow([(184, 244), (372, 244), (372, 160)], "redap")
    d.arrow([(184, 276), (512, 276)], "redap", t=0.78)
    return d


def log_and_ingest() -> Diagram:
    d = Diagram(
        "log-and-ingest",
        "Two paths into an .rrd file: a data generator writing directly, and existing data (MCAP, LeRobot, etc.) going through a converter",
    )
    d.node(200, 0, NW, NH, "Data generator")
    d.node(0, 56, NW, 88, "Existing data\n~MCAP\n~LeRobot\n~etc.", "page")
    d.node(200, 80, NW, NH, "Converter")
    d.node(424, 0, 120, 144, ".rrd", "page")
    d.arrow([(352, 20), (424, 20)])
    d.arrow([(152, 100), (200, 100)])
    d.arrow([(352, 100), (424, 100)])
    return d


def stream_to_viewer() -> Diagram:
    d = Diagram("stream-to-viewer", "The Logging SDK streaming data directly to the Viewer")
    d.node(0, 0, NW, NH, "Logging SDK")
    d.node(264, 0, NW, NH, "Viewer")
    d.arrow([(152, 20), (264, 20)], "Stream")
    return d


def save_and_load() -> Diagram:
    d = Diagram("save-and-load", "The Logging SDK saving data to an .rrd file, which is then loaded into the Viewer")
    d.node(0, 0, NW, NH, "Logging SDK")
    d.node(264, 0, 120, NH, ".rrd", "page")
    d.node(496, 0, NW, NH, "Viewer")
    d.arrow([(152, 20), (264, 20)], "Save")
    d.arrow([(384, 20), (496, 20)], "Load")
    return d


def viewer_sources() -> Diagram:
    d = Diagram(
        "viewer-sources",
        "Data sources feeding the Rerun Viewer: a data generator, .rrd files, automated importers for other formats, and the Rerun Catalog",
    )
    d.node(0, 88, 168, 88, "Supported formats\n~MCAP\n~LeRobot\n~etc.", "page")
    d.node(216, 0, NW, NH, "Data generator")
    d.node(216, 56, NW, NH, ".rrd", "page")
    d.node(216, 112, NW, NH, "Automated\nimporters")
    d.node(216, 168, NW, 48, "Rerun Catalog", "cyl")
    d.group(440, 0, 240, 216, "Rerun Viewer")
    d.panes(456, 32, 208, 168)
    d.arrow([(168, 132), (216, 132)])
    d.arrow([(368, 20), (440, 20)])
    d.arrow([(368, 76), (440, 76)])
    d.arrow([(368, 132), (440, 132)])
    d.arrow([(368, 196), (440, 196)])
    return d


def prepare_catalog() -> Diagram:
    d = Diagram(
        "prepare-catalog",
        "Create a dataset and write a recording: staging uploads the file, then registration indexes it in the catalog",
    )
    d.node(0, 8, 176, NH, "1. `create_dataset`")
    d.node(0, 64, 176, NH, "2. Dataset handle")
    d.node(0, 160, 112, NH, ".rrd file", "page")
    d.group(128, 112, 360, 112, "3. `dataset.write_*(…)`")
    d.node(144, 156, 144, 48, "Stage\n~upload file")
    d.node(328, 156, 144, 48, "Register\n~index file")
    d.node(528, 0, NW, 224, "Rerun Catalog", "cyl")
    d.arrow([(176, 28), (528, 28)], "Dataset name")
    d.arrow([(528, 84), (176, 84)], "Returns")
    d.arrow([(112, 180), (144, 180)])
    d.arrow([(288, 180), (328, 180)])
    d.arrow([(472, 180), (528, 180)])
    return d


def query_catalog() -> Diagram:
    d = Diagram(
        "query-catalog",
        "Querying the Rerun Catalog: a dataset handle returns a DataFrame, and a select and where query on it returns the query result",
    )
    d.node(0, 16, 176, NH, "1. Dataset handle")
    d.node(0, 72, 176, NH, "2. DataFrame")
    d.node(0, 128, 176, NH, "3. DataFrame")
    d.node(0, 184, 176, NH, "4. Query result", "page")
    d.group(424, 0, 256, 240, "Rerun Catalog", "cyl")
    d.group(460, 64, 184, 136, "`my_dataset`")
    d.node(476, 96, NW, NH, "`segment_a`")
    d.node(476, 144, NW, NH, "`segment_b`")
    d.arrow([(176, 36), (424, 36)], "`dataset.reader(index=…)`")
    d.arrow([(424, 92), (176, 92)], "Returns")
    d.arrow([(176, 148), (424, 148)], "`df.select(…).where(…)`")
    d.arrow([(424, 204), (176, 204)], "Returns")
    return d


def dataloader() -> Diagram:
    d = Diagram(
        "dataloader", "A query feeding a dataloader that reads from the Rerun Catalog, which returns training batches"
    )
    d.node(0, 4, 120, NH, "Query")
    d.node(184, 4, NW, NH, "Dataloader")
    d.node(184, 60, NW, NH, "Batches")
    d.node(400, 0, NW, 104, "Rerun Catalog", "cyl")
    d.arrow([(120, 24), (184, 24)])
    d.arrow([(336, 24), (400, 24)])
    d.arrow([(400, 80), (336, 80)])
    return d


def chunk_pipeline() -> Diagram:
    d = Diagram(
        "chunk-pipeline",
        "A chunk pipeline: a reader feeds a store or a LazyChunkStream, shaped by filter, lenses, and map, ending in a terminal call",
    )
    d.node(0, 72, 112, NH, "Reader", "para")
    d.node(184, 0, 104, 48, "Store", "cyl")
    d.node(368, 72, 144, NH, "`LazyChunkStream`")
    d.node(568, 72, 112, NH, "Terminal\ncall", "para")
    d.arrow([(56, 72), (56, 28), (184, 28)], "`.store()`", seg=1)
    d.arrow([(288, 28), (408, 28), (408, 72)], "`.stream()`")
    d.arrow([(112 - SLANT / 2, 92), (368, 92)], "`.stream()`")
    d.arrow([(512, 92), (568 + SLANT / 2, 92)])
    d.arrow([(416, 112), (416, 140), (464, 140), (464, 112)])
    d.caption(440, 158, "`filter`/`lenses`/`map`/…")
    return d


def catalog_object_model() -> Diagram:
    d = Diagram(
        "catalog-object-model",
        "A catalog dataset with segment_a and segment_b, whose base and extra layers each point to an .rrd file in an object store",
    )
    d.group(0, 0, 368, 304, "Catalog", "cyl")
    d.group(16, 56, 336, 216, "`my_dataset`")
    d.group(32, 88, 304, 56, "`segment_a`", label_dy=28)
    d.node(168, 96, 152, NH, 'Layer "base"', "para")
    d.group(32, 152, 304, 104, "`segment_b`", label_dy=28)
    d.node(168, 160, 152, NH, 'Layer "base"', "para")
    d.node(168, 208, 152, NH, 'Layer "extra"', "para")

    d.group(472, 44, 208, 232, "Object store", "cyl")
    d.node(500, 96, NW, NH, "`recording_a.rrd`", "page")
    d.node(500, 160, NW, NH, "`recording_b.rrd`", "page")
    d.node(500, 208, NW, NH, "`extra_b.rrd`", "page")

    for y in (116, 180, 228):
        d.arrow([(500, y), (320 - SLANT / 2, y)])
    return d


def schema_stack() -> Diagram:
    d = Diagram(
        "schema-stack",
        "my_dataset schema stacked on segment_a schema (base and extra layer schemas) and segment_b schema (base schema)",
    )
    d.node(0, 0, 488, NH, "`my_dataset` schema")
    d.node(0, 48, 240, NH, "`segment_a` schema")
    d.node(248, 48, 240, NH, "`segment_b` schema")
    d.node(0, 96, 116, NH, "Base schema")
    d.node(124, 96, 116, NH, "Extra schema")
    d.node(248, 96, 240, NH, "Base schema")
    return d


def dataframe_query() -> Diagram:
    d = Diagram(
        "dataframe-query",
        "A dataframe query: a Dataset, optionally filtered into a Dataset view, read into a DataFusion DataFrame, then collected into rows",
    )
    d.node(0, 0, 96, 48, "Dataset", "cyl")
    d.node(264, 6, 128, NH, "Dataset view")
    d.node(496, 6, 184, NH, "DataFusion DataFrame")
    d.node(504, 120, 176, 48, "Materialized rows\n~Arrow RecordBatch", "page")
    d.arrow([(96, 26), (264, 26)], "`filter_contents()`\n`filter_segments()`")
    d.arrow([(392, 26), (496, 26)], "`reader()`")
    d.arrow([(48, 48), (48, 84), (536, 84), (536, 46)], "`reader()`", seg=1)
    d.arrow([(608, 46), (608, 120)], "`collect()`")
    return d


def ros() -> Diagram:
    d = Diagram(
        "ros",
        "ROS 2 data reaches .rrd recordings through the Rerun SDK, rosbag2, or MCAP import, "
        "which are viewed, or registered to a catalog for queries and training",
    )
    d.group(0, 32, 184, 232, "ROS 2")
    d.node(16, 72, NW, NH, "Nodes")
    d.node(16, 144, NW, NH, "rosbag2")
    d.node(16, 208, NW, NH, "MCAP", "page")
    d.arrow([(92, 112), (92, 144)])
    d.arrow([(92, 184), (92, 208)])

    d.node(296, 72, 88, 176, ".rrd", "page")
    d.arrow([(168, 92), (296, 92)], "Log SDK", t=0.4)
    d.arrow([(168, 164), (296, 164)], "`-s rrd`", t=0.4)
    d.arrow([(168, 228), (296, 228)], "Import")
    d.arrow([(272, 164), (272, 16), (588, 16), (588, 72)], "Stream", seg=1)
    d.junction(272, 92)
    d.junction(272, 164)
    d.node(304, 280, 72, NH, ".rrd", "page", dashed=True)

    d.node(496, 72, 184, NH, "Viewer")
    d.node(496, 144, 184, 56, "Rerun DB Local\n~or Rerun DB", "cyl")
    d.node(496, 232, 88, NH, "Queries")
    d.node(592, 232, 88, NH, "Training")
    d.arrow([(384, 92), (496, 92)], "Load")
    d.arrow([(384, 172), (496, 172)], "Register")
    d.arrow([(376, 300), (440, 300), (440, 188), (496, 188)], "Extra\nlayers", seg=1)
    d.arrow([(588, 144), (588, 112)])
    d.arrow([(540, 200), (540, 232)])
    d.arrow([(636, 200), (636, 232)])
    return d


def lerobot() -> Diagram:
    d = Diagram(
        "lerobot",
        "Robot data and LeRobot datasets become one .rrd recording per episode, registered to a catalog "
        "that serves queries and the dataloader, and can be exported back to a LeRobot dataset",
    )
    d.node(0, 16, 152, 56, "Raw robot data")
    d.node(0, 120, 152, 56, "LeRobot dataset", "page")
    d.node(256, 16, 112, 160, ".rrd\n~per episode", "page")
    d.node(272, 200, 80, NH, ".rrd", "page", dashed=True)
    d.arrow([(152, 44), (256, 44)], "Log SDK")
    d.arrow([(152, 148), (256, 148)], "Import")

    d.node(480, 12, 200, NH, "Viewer")
    d.node(480, 92, 200, 72, "Rerun DB Local\n~or Rerun DB", "cyl")
    d.node(480, 200, 88, NH, "Queries")
    d.node(576, 200, 104, NH, "Dataloader")
    d.node(576, 280, 104, NH, "Training")
    d.arrow([(368, 32), (480, 32)], "Stream /\nload")
    d.arrow([(368, 128), (480, 128)], "Register")
    d.arrow([(352, 220), (440, 220), (440, 148), (480, 148)], "Extra\nlayers", seg=1)
    d.arrow([(580, 92), (580, 52)])
    d.arrow([(524, 164), (524, 200)])
    d.arrow([(628, 164), (628, 200)])
    d.arrow([(628, 240), (628, 280)])
    d.arrow([(524, 240), (524, 336), (120, 336), (120, 176)], "Export", seg=1, dashed=True)
    d.arrow([(76, 176), (76, 360), (628, 360), (628, 320)], dashed=True)
    return d


def viewer_overview() -> Diagram:
    d = Diagram(
        "viewer-overview",
        "How data reaches a recording: a Rerun DB server holds tables and datasets, the Viewer catalog holds a dataset "
        "named after the application ID, and a live stream or import opens directly as a recording, which contains "
        "views that draw entities with visualizers. Green marks browsing datasets and tables, "
        "light blue marks inspecting one recording.",
    )
    d.node(0, 0, 200, NH, "Rerun DB server")
    d.node(232, 0, 200, NH, "Viewer catalog")
    d.node(472, 0, 212, NH, "Live stream or import")

    d.node(0, 104, 112, NH, "Table", accent="green")
    d.node(144, 104, 392, NH, "Dataset", accent="green")
    d.node(0, 184, 112, NH, "Rows", accent="green")
    d.node(144, 184, 136, NH, "Segment table", accent="green")
    d.node(296, 184, 112, NH, "Assets", accent="green")
    d.node(424, 184, 112, NH, "Schema", accent="green")
    d.arrow([(56, 40), (56, 104)], "Entry")
    d.arrow([(176, 40), (176, 104)], "Entry")
    d.arrow([(332, 40), (332, 104)], "Dataset named\nafter the app ID")
    d.arrow([(56, 144), (56, 184)])
    for x in (212, 352, 480):
        d.arrow([(x, 144), (x, 184)])

    d.node(0, 312, 684, NH, "Recording", accent="sky")
    d.node(0, 400, 684, NH, "Views", accent="sky")
    d.node(0, 488, 684, NH, "Visualizers", accent="sky")
    d.arrow([(56, 224), (56, 312)], "Link column", dashed=True)
    d.arrow([(212, 224), (212, 312)], "Open a segment")
    d.arrow([(352, 224), (352, 312)], "Loaded with\nthe segment", dashed=True)
    d.arrow([(600, 40), (600, 312)], "Grouped by app ID,\nno dataset page", t=0.62)
    d.arrow([(342, 352), (342, 400)], "Contains")
    d.arrow([(342, 440), (342, 488)], "Draws entities with")

    d.mark(0, 570, 10, 10, "green")
    d.label(18, 575, "Browse datasets and tables", tone="green")
    d.label(
        18, 597, "Many segments or rows at a time\nTable blueprint: columns, filters, cards, previews", tone="muted"
    )
    d.mark(344, 570, 10, 10, "sky")
    d.label(362, 575, "Inspect recordings", tone="sky")
    d.label(362, 597, "One recording at a time\nRecording blueprint: layout, panels, views, mappings", tone="muted")
    return d


def teleop_livekit_bridge() -> Diagram:
    d = Diagram(
        "teleop-livekit-bridge",
        "On the robot, a Rerun recording stream runs inside your robot code and has two sinks: a file sink that saves "
        "the recording, and a gRPC sink to a Rerun Relay that the bridge reads from. Video and data go over WebRTC "
        "through a LiveKit room to the operator's side of the bridge, which feeds the Rerun Viewer over gRPC. Commands "
        "from the operator's input device travel back through the room to the bridge on the robot, which hands them "
        "to your robot code over UDP.",
    )
    d.group(0, 0, 260, 404, "Robot")
    d.group(314, 0, 164, 404, "LiveKit room")
    d.group(532, 0, 148, 404, "Operator")
    d.group(20, 32, 224, 80, "Your robot code")
    d.node(32, 60, 200, NH, "`RecordingStream`")
    d.node(20, 156, 96, NH, "Recording", "page")
    d.node(132, 156, 112, NH, "Rerun Relay")
    d.node(128, 244, 116, 48, "`rerun-livekit`\n`robot`")
    d.node(330, 248, 132, NH, "Video and data")
    d.node(330, 344, 132, NH, "Commands")
    d.node(548, 156, 116, NH, "Rerun Viewer")
    d.node(548, 244, 116, 48, "`rerun-livekit`\n`operator`")
    d.node(548, 340, 116, 48, "Your input\ndevice")

    d.arrow([(68, 100), (68, 156)], "`FileSink`")
    d.arrow([(188, 100), (188, 156)], "`GrpcSink`")
    d.arrow([(188, 196), (188, 244)], "gRPC")
    d.arrow([(244, 268), (330, 268)], "WebRTC")
    d.arrow([(462, 268), (548, 268)], "WebRTC")
    d.arrow([(606, 244), (606, 196)], "gRPC")
    d.arrow([(548, 364), (462, 364)], "WebRTC")
    d.arrow([(330, 364), (188, 364), (188, 292)], "WebRTC", t=0.3)
    d.arrow([(128, 268), (10, 268), (10, 72), (20, 72)], "Commands\nover UDP")
    return d


def chunk_anatomy() -> Diagram:
    d = Diagram(
        "chunk-anatomy",
        "A chunk: a header with the chunk ID, entity path, and metadata, then a row ID column, an index column, "
        "and component columns that hold one component batch per row, or none",
    )
    d.box(160, 40, 448, 232, tight=True)
    d.box(176, 56, 416, 32, tight=True)
    d.mark(188, 69, 64)
    d.mark(264, 69, 160)
    d.mark(436, 69, 96)
    for x, w in ((176, 72), (260, 72), (344, 120), (476, 116)):
        d.box(x, 104, w, 152, tight=True)
    rows = (128, 160, 192, 224)
    for y, positions, colors in zip(rows, (96, None, 64, 64), (56, 56, 92, 56), strict=True):
        d.mark(188, y, 48, tone=ROW_ID)
        d.mark(272, y, 48, tone=INDEX)
        if positions:
            d.mark(356, y, positions, tone=COMPONENT)
        d.mark(488, y, colors, tone=COMPONENT)

    for cx, text in ((220, "Chunk ID"), (344, "Entity path"), (484, "Metadata")):
        d.label(cx, 12, text, anchor="middle", tone="muted")
        d.leader([(cx, 22), (cx, 72)])
    d.label(0, 72, "Chunk header", tone="muted")
    d.leader([(96, 72), (176, 72)])
    d.label(0, 131, "Row ID", tone="muted")
    d.leader([(56, 131), (188, 131)])
    d.label(288, 304, "Index column", anchor="middle", tone="muted")
    d.leader([(288, 292), (288, 256)])
    d.label(404, 304, "Component column", anchor="middle", tone="muted")
    d.leader([(404, 292), (404, 256)])
    d.label(536, 304, "Component batch", anchor="middle", tone="muted")
    d.leader([(536, 292), (536, 227)])
    return d


def chunk_shapes() -> Diagram:
    d = Diagram(
        "chunk-shapes",
        "A tall chunk with many rows of small, high-frequency components, "
        "next to a wide chunk with a single row holding one large component",
    )
    d.box(40, 0, 136, 232, tight=True)
    d.box(52, 12, 112, 20, tight=True)
    d.mark(60, 19, 32)
    d.mark(100, 19, 56)
    for x, tone in ((52, ROW_ID), (92, INDEX), (132, COMPONENT)):
        d.box(x, 44, 32, 176, tight=True)
        for i in range(12):
            d.mark(x + 6, 54 + i * 13.5, 20, tone=tone)
    d.label(108, 264, "Chunk with many rows of\nsmall, high-frequency components", anchor="middle", tone="muted")

    d.box(280, 76, 400, 80, tight=True)
    d.box(292, 88, 376, 20, tight=True)
    d.mark(300, 95, 32)
    d.mark(340, 95, 56)
    d.box(292, 120, 32, 24, tight=True)
    d.box(332, 120, 32, 24, tight=True)
    d.box(372, 120, 296, 24, tight=True)
    d.mark(298, 129, 20, tone=ROW_ID)
    d.mark(338, 129, 20, tone=INDEX)
    d.mark(380, 129, 280, tone=COMPONENT)
    d.label(480, 264, "Chunk with a single row\nholding one large component", anchor="middle", tone="muted")
    return d


TICKS = (42, 43, 44, 45, 46, 47)
# One entity with two component streams, then another: the times at which each stream has a batch.
STREAMS = ((42, 44), (43, 44, 45, 47), (42, 43, 47), (43, 45, 46, 47))


def entity_streams() -> Diagram:
    d = Diagram(
        "entity-streams",
        "A recording along a timeline: each entity is a group of component streams, "
        "and each dot on a stream is a component batch",
    )

    def tx(t: int) -> float:
        return 232 + (t - TICKS[0]) * 84

    d.box(176, 0, 508, 272, tight=True)
    for t in TICKS:
        d.label(tx(t), 24, str(t), anchor="middle", tone=INDEX)
        d.mark(tx(t) - 0.75, 36, 1.5, 6, INDEX)
    lanes = (76, 116, 184, 224)
    d.box(192, 56, 476, 80, tight=True)
    d.box(192, 164, 476, 80, tight=True)
    for y, times in zip(lanes, STREAMS, strict=True):
        d.box(200, y - 12, 460, 24, tight=True)
        for t in times:
            d.dot(tx(t), y, COMPONENT)

    d.label(0, 8, "Recording", tone="muted")
    d.leader([(76, 8), (176, 8)])
    d.label(0, 39, "Timeline", tone="muted")
    d.leader([(68, 39), (tx(42) - 6, 39)])
    d.label(0, 96, "Entity", tone="muted")
    d.leader([(52, 96), (192, 96)])
    d.label(0, 184, "Component stream", tone="muted")
    d.leader([(124, 184), (200, 184)])
    d.label(0, 224, "Component batch", tone="muted")
    d.leader([(116, 224), (tx(43) - 6, 224)])
    return d


def _query_timeline(d: Diagram) -> tuple[list[int], list[int]]:
    """The frame, ticks and streams shared by the query diagrams. Returns the x of each tick and the y of each stream."""
    xs = [40 + i * 72 for i in range(len(TICKS))]
    ys = [88, 128, 168, 208]
    d.box(0, 0, 440, 240, tight=True)
    return xs, ys


def latest_at() -> Diagram:
    d = Diagram(
        "latest-at",
        "A latest-at query at time 46 returns, for each component stream, the last batch logged at or before 46",
    )
    xs, ys = _query_timeline(d)
    at = TICKS.index(46)
    for i, t in enumerate(TICKS):
        d.label(xs[i], 24, str(t), anchor="middle", tone=INDEX if i == at else "muted")
        if i != at:
            d.mark(xs[i] - 0.75, 40, 1.5, 6, "muted")
    d.line([(xs[at], 40), (xs[at], 228)], INDEX)
    for y, times in zip(ys, STREAMS, strict=True):
        latest = max(t for t in times if t <= 46)
        for t in times:
            x = xs[TICKS.index(t)]
            d.dot(x, y, COMPONENT if t == latest else "muted")
        if latest != 46:
            d.line([(xs[TICKS.index(latest)] + 8, y), (xs[at] - 8, y)], COMPONENT, dotted=True)
            d.dot(xs[at], y, COMPONENT, hollow=True)
    d.label(480, 100, "Query result", tone="muted")
    d.label(480, 124, "Latest-at 46")
    return d


def range_query() -> Diagram:
    d = Diagram(
        "range-query",
        "A range query from 43 to 45 returns every batch of each component stream logged in that range",
    )
    xs, ys = _query_timeline(d)
    lo, hi = TICKS.index(43), TICKS.index(45)
    d.box(xs[lo] - 28, 8, xs[hi] - xs[lo] + 56, 224, tight=True, accent=INDEX)
    for i, t in enumerate(TICKS):
        inside = lo <= i <= hi
        d.label(xs[i], 24, str(t), anchor="middle", tone=INDEX if inside else "muted")
        d.mark(xs[i] - 0.75, 40, 1.5, 6, INDEX if inside else "muted")
    for y, times in zip(ys, STREAMS, strict=True):
        for t in times:
            d.dot(xs[TICKS.index(t)], y, COMPONENT if 43 <= t <= 45 else "muted")
    d.label(480, 100, "Query result", tone="muted")
    d.label(480, 124, "Range 43–45")
    return d


# The columns of the chunk that the row below is appended to: (x, width, tone).
ROW_COLUMNS = ((48, 48, ROW_ID), (112, 48, INDEX), (176, 48, INDEX), (240, 48, INDEX))
ROW_COMPONENTS = ((320, 112), (448, 112))


def build_row() -> Diagram:
    d = Diagram(
        "build-row",
        "rr.set_time sets the step timeline in the SDK's time context. rr.log then makes a row from a new row ID, "
        "the values of the custom and built-in timelines, and the component batches passed to it",
    )
    d.node(0, 0, 296, NH, '`rr.set_time({purple:"step"}, sequence={purple:42})`')
    d.arrow([(296, 20), (428, 20), (428, 64)], tone=INDEX)
    d.group(280, 64, 296, 160, "Time context", accent=INDEX)
    d.label(296, 108, "Custom timeline", tone="muted")
    d.label(296, 124, "`{purple:step: 42}`")
    d.label(296, 168, "Built-in timelines", tone="muted")
    d.label(296, 184, "`{purple:log_time}`")
    d.label(296, 204, "~`{purple:log_tick}` if enabled")
    # Each value of the time context goes to its own column of the row, from the line it is on.
    d.arrow([(280, 124), (136, 124), (136, 260)], tone=INDEX)
    d.arrow([(280, 184), (200, 184), (200, 260)], tone=INDEX)
    d.arrow([(280, 204), (264, 204), (264, 260)], dashed=True, tone=INDEX)

    d.box(0, 248, 576, 40)
    d.label(16, 268, "Row")
    for x, w, tone in ROW_COLUMNS:
        d.mark(x + 8, 265, w - 16, tone=tone)
    for x, w in ROW_COMPONENTS:
        d.mark(x + 8, 265, w - 16, tone=COMPONENT)
    d.label(72, 228, "{sky:Row ID}", anchor="middle")
    d.leader([(72, 236), (72, 265)])

    code = 'rr.log("path/to/points", rr.Points3D(positions, colors=colors))'
    x0 = 48 + (512 - text_width(code, code=True)) / 2
    d.node(
        48, 336, 512, NH, '`rr.log("path/to/points", {green:rr.Points3D}({green:positions}, colors={green:colors}))`'
    )
    # Each argument points at the component batch it becomes.
    for i, arg in ((code.index("positions"), "positions"), (code.rindex("colors"), "colors")):
        ax = x0 + text_width(code[:i] + arg[: len(arg) // 2], code=True)
        d.arrow([(ax, 336), (ax, 276)], tone=COMPONENT)
    # The archetype tags each of its component batches. Each of these lands just left of its batch's arrow;
    # the one to the nearer batch starts left and turns higher, so the two do not cross.
    d.arrow([(304, 336), (304, 300), (367, 300), (367, 276)], dashed=True, tone=COMPONENT)
    d.arrow([(320, 336), (320, 316), (491, 316), (491, 276)], dashed=True, tone=COMPONENT)
    d.label(296, 320, "~metadata", anchor="end")
    d.label(520, 312, "{green:Component batches}")
    return d


def build_chunk() -> Diagram:
    d = Diagram(
        "build-chunk",
        "The batcher appends each value of a row to the matching column of the current chunk for the row's entity "
        "path, and sends the chunk on",
    )
    d.label(140, 8, "`path/to/points`", anchor="middle", tone="muted")
    d.leader([(140, 18), (140, 69)])
    d.box(0, 32, 576, 184, tight=True)
    d.label(16, 52, "Chunk")
    d.box(12, 60, 552, 20, tight=True)
    d.mark(24, 67, 56)
    d.mark(96, 67, 96, tone="strong")
    d.mark(208, 67, 48)
    columns = [*ROW_COLUMNS, *((x, w, COMPONENT) for x, w in ROW_COMPONENTS)]
    for x, w, tone in columns:
        d.box(x, 92, w, 112, tight=True)
        for i in range(3):
            d.mark(x + 8, 106 + i * 18, w - 16, tone=tone)
        d.box(x + 4, 158 + 18 * 0, w - 8, 18, tight=True, dashed=True)
        d.mark(x + 8, 164, w - 16, tone=tone)

    d.box(0, 264, 576, 40)
    d.label(16, 284, "Row")
    for x, w, tone in columns:
        d.mark(x + 8, 281, w - 16, tone=tone)
        d.arrow([(x + w / 2, 276), (x + w / 2, 176)])

    d.arrow([(576, 124), (684, 124)], "Send")
    return d


def customize_view() -> Diagram:
    d = Diagram(
        "customize-view",
        "A view blueprint: the view's entities, and component mappings fed by overrides and defaults, "
        "go into visualizers that draw the view from the recording",
    )
    d.label(56, 12, "`rr.log()`", anchor="middle", tone="muted")
    d.arrow([(56, 24), (56, 72)])
    d.node(0, 72, 112, 64, "Recording", "cyl")
    d.arrow([(112, 108), (152, 108)])

    d.group(152, 0, 384, 280, "View blueprint")
    d.node(168, 40, 152, NH, "Entities")
    d.node(168, 120, 168, NH, "Component mappings")
    d.node(168, 216, 80, NH, "Overrides")
    d.node(256, 216, 80, NH, "Defaults")
    d.arrow([(208, 216), (208, 160)])
    d.arrow([(296, 216), (296, 160)])
    d.node(384, 40, 136, 120, "Visualizers", accent="red")
    d.arrow([(320, 60), (384, 60)])
    d.arrow([(336, 140), (384, 140)])

    d.label(628, 40, "Rendered view", anchor="middle", tone="muted")
    d.panes(576, 56, 104, 88)
    d.arrow([(520, 100), (576, 100)])
    return d


def external_importer() -> Diagram:
    d = Diagram(
        "external-importer",
        "An external importer: when a file is opened, the Rerun Viewer runs a rerun-importer executable "
        "with the file's path as an argument, and reads the data it logs to stdout",
    )
    d.node(0, 0, 152, 48, "File", "page")
    d.group(0, 96, 216, 136, "`rerun-importer-…`")
    d.node(16, 136, 184, 72, "Rerun SDK\n~Python, Rust or C++")
    d.group(464, 0, 220, 232, "Rerun Viewer")
    d.panes(480, 32, 188, 184)
    d.arrow([(152, 24), (464, 24)], "Open")
    d.arrow([(464, 152), (216, 152)], "`argv`: path")
    d.arrow([(200, 192), (464, 192)], "`stdout`: logged data")
    return d


def blueprint_sources() -> Diagram:
    d = Diagram(
        "blueprint-sources",
        "Where the current recording blueprint comes from: heuristics generated from the recording, "
        "your edits, and a default blueprint from code or an .rrd or .rbl file. "
        "Resetting goes back to the default, or to the heuristics when there is none",
    )
    d.group(144, 0, 540, 360, "Viewer")
    d.node(176, 40, 136, 56, "Recording", "cyl")
    d.node(176, 128, 136, NH, "Heuristics")
    d.node(360, 208, 136, NH, "Current blueprint", accent="sky")
    d.node(360, 304, 136, NH, "Default blueprint")
    d.label(610, 48, "Viewport", anchor="middle", tone="muted")
    d.panes(552, 64, 116, 88)

    d.arrow([(244, 96), (244, 128)])
    d.arrow([(312, 148), (428, 148), (428, 208)], "Reset", seg=1, t=0.55)
    d.arrow([(428, 304), (428, 248)], "Reset")
    d.arrow([(312, 72), (552, 72)])
    d.arrow([(496, 228), (610, 228), (610, 152)])
    d.label(0, 228, "Your edits")
    d.arrow([(76, 228), (360, 228)])
    d.label(0, 324, "Code, or an\n`.rrd` or `.rbl` file")
    d.arrow([(128, 324), (360, 324)])
    return d


def transform_frames_implicit() -> Diagram:
    d = Diagram(
        "transform-frames-implicit",
        "Entities /robot, /robot/arm and /robot/arm/gripper, each linked to its implicit tf# frame, "
        "with the frames chained from child to parent",
    )
    for y, path in ((0, "/robot"), (80, "/robot/arm"), (160, "/robot/arm/gripper")):
        d.node(0, y, 192, NH, f"`{path}`", "hex")
        d.node(304, y, 208, NH, f"`tf#{path}`")
        d.line([(192, y + 20), (304, y + 20)])
    d.arrow([(408, 160), (408, 120)])
    d.arrow([(408, 80), (408, 40)])
    return d


def transform_frames_mixed() -> Diagram:
    d = Diagram(
        "transform-frames-mixed",
        "Entity /robot linked to its implicit frame tf#/robot, and entities /arm and /gripper "
        "both linked to the named frame arm_frame, a child of tf#/robot",
    )
    d.node(0, 0, 192, NH, "`/robot`", "hex")
    d.node(0, 80, 192, NH, "`/arm`", "hex")
    d.node(0, 160, 192, NH, "`/gripper`", "hex")
    d.node(304, 0, 208, NH, "`tf#/robot`")
    d.node(304, 160, 208, NH, "`arm_frame`")
    d.line([(192, 20), (304, 20)])
    d.line([(192, 100), (248, 100), (248, 180)])
    d.line([(192, 180), (304, 180)])
    d.junction(248, 180)
    d.arrow([(408, 160), (408, 40)])
    return d


# The gRPC diagrams of the gRPC API reference: which process serves which service, and who calls it.
# Clients are on the left, and servers on the right, from `GRPC_SERVER_X`.
GRPC_SERVER_X = 440


def grpc_legend() -> Diagram:
    d = Diagram(
        "grpc-legend",
        "Legend of the gRPC diagrams: a bright frame is a process, a dotted frame is a connection or the server that accepts it, a box is a service client or a service server, and an arrow is a request from client to server",
    )
    d.process(0, 0, 32, 20, "")
    d.label(44, 10, "~A process")
    d.arrow([(0, 42), (32, 42)])
    d.label(44, 42, "~A request, from client to server")
    d.group(288, 0, 32, 20, "", dotted=True)
    d.label(332, 10, "~A connection, or the server that accepts it")
    d.box(288, 32, 32, 20)
    d.label(332, 42, "~A service client, or a service server")
    return d


def grpc_sdk_viewer() -> Diagram:
    d = Diagram(
        "grpc-sdk-viewer",
        "A Python script spawns a Viewer. Its logging sink calls WriteMessages, rr.Viewer calls WriteTable and ViewerControl over one connection, and CatalogClient uses the internal catalog. All of them reach the Viewer's gRPC server on port 9876, which serves MessageRelayService, ViewerControlService, and RerunCloudService",
    )
    sx = GRPC_SERVER_X

    d.process(0, 0, 296, 400, "Your Python script")
    d.group(16, 32, 264, 88, "Logging sink: `rr.spawn()`, `rr.log()`", dotted=True)
    d.node(32, 64, 232, NH, "`MessageRelayService` client")
    d.group(16, 136, 264, 136, "`rr.Viewer`", dotted=True)
    d.node(32, 168, 232, NH, "`MessageRelayService` client")
    d.node(32, 216, 232, NH, "`ViewerControlService` client")
    d.group(16, 288, 264, 96, "`rr.catalog.CatalogClient`", dotted=True)
    d.node(32, 320, 232, 48, "`RerunCloudService` client")

    d.process(sx, 0, 304, 400, "`rerun` Viewer, started by `rr.spawn()`")
    d.group(sx + 16, 32, 272, 352, "gRPC server on `:9876`", dotted=True)
    d.node(sx + 32, 64, 240, 144, "`MessageRelayService` server")
    d.node(sx + 32, 216, 240, NH, "`ViewerControlService` server")
    d.node(sx + 32, 320, 240, 48, "`RerunCloudService` server\n~internal catalog")

    d.arrow([(264, 84), (sx + 32, 84)], "`WriteMessages`")
    d.arrow([(264, 188), (sx + 32, 188)], "`WriteTable`")
    d.arrow([(264, 236), (sx + 32, 236)], "`ViewerControl`")
    d.arrow([(264, 344), (sx + 32, 344)], "catalog API")
    return d


def grpc_mcp() -> Diagram:
    d = Diagram(
        "grpc-mcp",
        "A coding agent starts rerun mcp and talks MCP to it over stdio. rerun mcp calls ViewerControl and EguiInspect on the Viewer's ViewerControlService over one connection, and uses the Viewer's internal catalog over another",
    )
    sx = GRPC_SERVER_X

    d.process(0, 0, 296, 96, "Coding agent: Claude Code, …")
    d.node(32, 32, 232, NH, "MCP client")

    d.process(0, 144, 296, 312, "`rerun mcp`, started by the agent")
    d.node(32, 176, 232, NH, "MCP server")
    d.group(16, 232, 264, 88, "Viewer connection", dotted=True)
    d.node(32, 264, 232, NH, "`ViewerControlService` client")
    d.group(16, 336, 264, 104, "Catalog connection", dotted=True)
    d.node(32, 368, 232, 56, "`RerunCloudService` client")
    d.arrow([(232, 72), (232, 176)], "MCP over stdio", t=48 / 104)

    d.process(sx, 200, 304, 256, "`rerun` Viewer")
    d.group(sx + 16, 232, 272, 208, "gRPC server on `:9876`", dotted=True)
    d.node(sx + 32, 264, 240, NH, "`ViewerControlService` server")
    d.node(sx + 32, 368, 240, 56, "`RerunCloudService` server\n~internal catalog")

    d.arrow([(264, 284), (sx + 32, 284)], "`ViewerControl`\n`EguiInspect`")
    d.arrow([(264, 396), (sx + 32, 396)], "catalog API")
    return d


def grpc_mcp_web_viewer() -> Diagram:
    d = Diagram(
        "grpc-mcp-web-viewer",
        "A coding agent starts rerun mcp and talks MCP to it over stdio. Once the agent calls viewer_open_web, rerun mcp serves ReverseViewerControlService on 127.0.0.1. The web Viewer that the user opens from the link calls Subscribe on it over gRPC-Web, gets the requests of ViewerControlService on that stream, and sends back each answer with Respond",
    )
    sx = GRPC_SERVER_X

    d.process(0, 0, 296, 96, "Coding agent: Claude Code, …")
    d.node(32, 32, 232, NH, "MCP client")

    d.process(0, 144, 296, 144, "Browser")
    d.group(16, 176, 264, 96, "Web Viewer (Wasm)", dotted=True)
    d.node(32, 208, 232, 48, "`ReverseViewerControlService`\n~client, over gRPC-Web")

    d.process(sx, 0, 304, 288, "`rerun mcp`, started by the agent")
    d.node(sx + 32, 32, 240, NH, "MCP server")
    d.group(sx + 16, 176, 272, 96, "gRPC server on `127.0.0.1`", dotted=True)
    d.node(sx + 32, 208, 240, 48, "`ReverseViewerControlService`\n~server, from `viewer_open_web`")

    d.arrow([(264, 52), (sx + 32, 52)], "MCP over stdio")
    d.arrow([(264, 232), (sx + 32, 232)], "`Subscribe`\n`Respond`")
    return d


def grpc_web_viewer() -> Diagram:
    d = Diagram(
        "grpc-web-viewer",
        "A Python script serves a web Viewer. The browser loads the web Viewer app over HTTP from port 9090, served by rr.serve_web_viewer(). The web Viewer then calls ReadMessages over gRPC-Web on the script's MessageRelayService on port 9876, started by rr.serve_relay(), which rr.log() writes to in process",
    )
    sx = GRPC_SERVER_X

    d.process(0, 0, 296, 272, "Browser")
    d.group(16, 32, 264, 96, "Page load", dotted=True)
    d.node(32, 64, 232, 48, "HTTP client")
    d.group(16, 144, 264, 112, "Web Viewer (Wasm)", dotted=True)
    d.node(32, 184, 232, 48, "`MessageRelayService` client\n~over gRPC-Web")

    d.process(sx, 0, 304, 272, "Your Python script")
    d.group(sx + 16, 32, 272, 96, "HTTP server on `:9090`", dotted=True)
    d.node(sx + 32, 64, 240, 48, "Web Viewer app: HTML, JS, Wasm\n~from `rr.serve_web_viewer()`")
    d.group(sx + 16, 144, 272, 112, "Rerun Relay on `:9876`", dotted=True)
    d.node(
        sx + 32,
        176,
        240,
        64,
        "`MessageRelayService` server\n~from `rr.serve_relay()`\n~`rr.log()` writes to it in process",
    )

    d.arrow([(264, 88), (sx + 32, 88)], "HTTP `GET`")
    d.arrow([(264, 208), (sx + 32, 208)], "`ReadMessages`")
    return d


def grpc_relay() -> Diagram:
    d = Diagram(
        "grpc-relay",
        "A Rerun Relay started with rerun --serve-relay relays log data. A Python script calls WriteMessages on its MessageRelayService after rr.connect_grpc(), and a Viewer started with rerun --connect calls ReadMessages on it",
    )
    sx = GRPC_SERVER_X

    d.process(0, 0, 296, 136, "Your Python script")
    d.group(16, 32, 264, 88, "Logging sink: `rr.connect_grpc()`", dotted=True)
    d.node(32, 64, 232, NH, "`MessageRelayService` client")

    d.process(0, 168, 296, 136, "`rerun --connect`: a Viewer")
    d.group(16, 200, 264, 88, "Data source", dotted=True)
    d.node(32, 232, 232, NH, "`MessageRelayService` client")

    d.process(sx, 0, 304, 304, "`rerun --serve-relay`")
    d.group(sx + 16, 32, 272, 256, "Rerun Relay on `:9876`", dotted=True)
    d.node(sx + 32, 64, 240, 208, "`MessageRelayService` server\n~buffers and forwards")

    d.arrow([(264, 84), (sx + 32, 84)], "`WriteMessages`")
    d.arrow([(264, 252), (sx + 32, 252)], "`ReadMessages`")
    return d


def grpc_rerun_db() -> Diagram:
    d = Diagram(
        "grpc-rerun-db",
        "A Viewer, a web Viewer over gRPC-Web, and rr.catalog.CatalogClient in a Python script each call the catalog API of RerunCloudService, served by Rerun DB over HTTPS, or by Rerun DB Local (rerun server) on port 51234",
    )
    sx = GRPC_SERVER_X

    d.process(0, 0, 296, 136, "`rerun` Viewer")
    d.group(16, 32, 264, 88, "Catalog connection", dotted=True)
    d.node(32, 64, 232, NH, "`RerunCloudService` client")

    d.process(0, 168, 296, 144, "Browser")
    d.group(16, 200, 264, 96, "Web Viewer (Wasm)", dotted=True)
    d.node(32, 232, 232, 48, "`RerunCloudService` client\n~over gRPC-Web")

    d.process(0, 344, 296, 136, "Your Python script")
    d.group(16, 376, 264, 88, "`rr.catalog.CatalogClient`", dotted=True)
    d.node(32, 408, 232, NH, "`RerunCloudService` client")

    d.process(sx, 0, 304, 480, "Rerun DB, or Rerun DB Local (`rerun server`)")
    d.group(sx + 16, 32, 272, 432, "gRPC server: HTTPS, or `:51234`", dotted=True)
    d.node(sx + 32, 64, 240, 384, "`RerunCloudService` server")

    d.arrow([(264, 84), (sx + 32, 84)], "catalog API")
    d.arrow([(264, 256), (sx + 32, 256)], "catalog API")
    d.arrow([(264, 428), (sx + 32, 428)], "catalog API")
    return d


DIAGRAMS = [
    overview,
    log_and_ingest,
    stream_to_viewer,
    save_and_load,
    viewer_sources,
    prepare_catalog,
    query_catalog,
    dataloader,
    chunk_pipeline,
    catalog_object_model,
    schema_stack,
    dataframe_query,
    ros,
    lerobot,
    viewer_overview,
    teleop_livekit_bridge,
    chunk_anatomy,
    chunk_shapes,
    entity_streams,
    latest_at,
    range_query,
    build_row,
    build_chunk,
    customize_view,
    external_importer,
    blueprint_sources,
    transform_frames_implicit,
    transform_frames_mixed,
    grpc_legend,
    grpc_sdk_viewer,
    grpc_relay,
    grpc_web_viewer,
    grpc_mcp,
    grpc_mcp_web_viewer,
    grpc_rerun_db,
]
