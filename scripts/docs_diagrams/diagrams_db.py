"""
The diagrams of the product introduction and the Rerun DB pages, listed in `DB_DIAGRAMS`.

They follow the rules in `diagrams.py`. `sso-login` and the two widest scaling
diagrams have a compact layout for phones.
"""

from __future__ import annotations

from collections.abc import Callable
from functools import partial
from typing import Literal

from diagram import ICON, NH, Diagram

# What Rerun runs and what you run, the same in every diagram of these pages.
RERUN = "purple"
YOURS = "green"

TASKS = ("View", "Curate", "Query", "Transform", "Train")
TASK_W, TASK_GAP = 104, 16


def recording_flow() -> Diagram:
    d = Diagram(
        "recording-flow",
        "Log from a robot or import files to create recordings. Work with individual recordings or group them into "
        "datasets: view recordings, curate datasets, query sensor data by time range, transform recordings, "
        "or load training samples from a dataset.",
    )
    d.node(40, 0, 200, NH, "Log from a robot")
    d.node(344, 0, 200, NH, "Import existing files")
    d.node(192, 88, 200, 56, "Recordings\nand datasets", accent=YOURS)
    d.arrow([(140, 40), (140, 116), (192, 116)])
    d.arrow([(444, 40), (444, 116), (392, 116)])
    centers = [i * (TASK_W + TASK_GAP) + TASK_W / 2 for i in range(len(TASKS))]
    d.line([(292, 144), (292, 176)])
    d.line([(centers[0], 176), (centers[-1], 176)])
    for task, cx in zip(TASKS, centers, strict=True):
        d.node(cx - TASK_W / 2, 208, TASK_W, NH, task)
        d.arrow([(cx, 176), (cx, 208)])
    d.junction(292, 176)
    return d


def sdk_and_db() -> Diagram:
    # TODO(RR-6462): update the SDK and database labels to the new branding.
    d = Diagram(
        "sdk-and-db",
        "The Rerun SDK includes the Viewer and libraries for Python, Rust, and C++. Rerun manages Rerun DB for .rrd "
        "recordings in object storage. The SDK includes Rerun DB Local for recordings on local disk.",
    )
    d.group(0, 0, 368, 96, "Rerun SDK", accent=RERUN)
    d.node(12, 32, 164, 48, "Libraries\n~Python, Rust, C++")
    d.node(192, 32, 164, 48, "Viewer\n~Explore recordings")
    d.node(104, 120, 160, NH, "`.rrd` recordings", "page")
    d.line([(184, 96), (184, 120)])
    d.line([(184, 160), (184, 184)])
    d.line([(88, 208), (88, 184), (280, 184), (280, 208)])
    d.junction(184, 184)
    for x, store, db in (
        (0, "Object storage", "Rerun DB\n~Managed by Rerun"),
        (192, "Local disk", "Rerun DB Local\n~Part of the SDK"),
    ):
        d.node(x, 208, 176, 48, store, "cyl", accent=YOURS)
        d.node(x, 296, 176, 72, db, "cyl", accent=RERUN)
        d.arrow([(x + 88, 296), (x + 88, 256)], tone=RERUN)
    return d


def object_stores() -> Diagram:
    d = Diagram(
        "object-stores",
        "A Rerun DB deployment reads recordings from Amazon S3, Google Cloud Storage, and Azure Blob Storage.",
    )
    d.node(0, 64, 112, 56, "Rerun DB", "cyl", accent=RERUN)
    for y, store in ((0, "Amazon S3"), (64, "Google Cloud Storage"), (128, "Azure Blob Storage")):
        d.node(168, y, 184, 56, store, "cyl", accent=YOURS)
    d.line([(168, 30), (140, 30), (140, 158), (168, 158)])
    d.arrow([(168, 94), (112, 94)])
    d.junction(140, 94)
    return d


def db_architecture() -> Diagram:
    # TODO(RR-6462): update the Rerun DB labels to the new branding.
    d = Diagram(
        "db-architecture",
        "Your robots log recordings. Ingestion workers upload files to your object store and register their URLs "
        "with Rerun DB. Rerun manages the database, which indexes chunks in place and scales with demand. In these "
        "SDK workflows, Rerun DB returns matching chunk locations to Analytics, and Curation saves tables and segment "
        "properties to Rerun DB. Using signed URLs, Analytics, Training, and Transformation can read the chunk data "
        "directly from storage. Transformation uploads derived recordings to storage. "
        "Rerun DB streams recordings to the Viewer.",
    )
    d.group(184, 0, 248, 688, "Your robotics deployment", accent=YOURS)
    d.node(204, 40, 176, 64, "Robots\n~MCAP · RRD\n~LeRobot datasets")
    d.node(200, 136, 184, 48, "Ingestion workers\n~Convert and optimize")
    d.arrow([(292, 104), (292, 136)])
    d.node(
        200, 232, 184, 120, "Object storage\n~`.rrd` recordings\n~`.rbl` blueprints\n~S3 · R2 · Azure Blob · GCS", "cyl"
    )
    d.arrow([(292, 184), (292, 232)], "Upload")
    d.node(
        0, 232, 164, 128, "Rerun DB\n~Managed by Rerun\n~Persistent indexes\n~Scales with demand", "cyl", accent=RERUN
    )
    d.arrow([(200, 160), (40, 160), (40, 232)], "Register URLs", tone=RERUN)
    d.arrow([(232, 232), (232, 208), (88, 208), (88, 232)], "Read-only\naccess", seg=1, t=0.61, tone=RERUN)
    d.group(200, 392, 184, 208, "Rerun SDK")
    for i, task in enumerate(("Analytics", "Curation", "Training", "Transformation")):
        d.node(216, 424 + i * 42, 152, 32, task)
    d.node(204, 632, 176, NH, "Rerun Viewer")
    d.arrow([(88, 360), (88, 440), (216, 440)], "Find\nchunks", seg=1, tone=RERUN)
    d.arrow([(216, 482), (36, 482), (36, 360)], "Save tables\nand properties", t=0.55, tone=RERUN)
    d.arrow([(14, 360), (14, 652), (204, 652)], tone=RERUN)
    d.arrow([(352, 348), (352, 368), (400, 368), (400, 566), (368, 566)], "Read", seg=2, t=0.12)
    for y in (440, 524):
        d.arrow([(400, y), (368, y)])
        d.junction(400, y)
    d.arrow([(292, 600), (292, 616), (424, 616), (424, 292), (384, 292)], "Upload", seg=1)
    return d


def scaling_components() -> Diagram:
    d = Diagram(
        "scaling-components",
        "Dataset queries go to Rerun DB queriers, which load persistent dataset indexes to locate matching chunks. "
        "Writers publish those indexes after reading RRD footers and recording properties from your object store.",
    )
    d.node(16, 0, 168, NH, "Dataset queries", "para")
    d.group(0, 64, 364, 232, "Rerun DB", accent=RERUN)
    d.label(352, 82, "Managed by Rerun", anchor="end", tone="muted")
    for y, label in ((112, "Queriers\n~Locate chunks"), (216, "Writers\n~Index recordings")):
        # A stack of processes: as many as the load needs.
        for offset in (8, 4):
            d.box(16 + offset, y - offset, 154, 56, accent=RERUN)
        d.node(16, y, 154, 56, label, accent=RERUN)
    d.node(208, 152, 140, 80, "Persistent\ndataset indexes", "cyl", accent=RERUN)
    d.arrow([(100, 40), (100, 104)])
    d.arrow([(278, 152), (278, 140), (170, 140)], tone=RERUN)
    d.arrow([(170, 244), (278, 244), (278, 232)], tone=RERUN)
    d.node(8, 352, 184, 80, "Your object store\n~`.rrd` recordings\n~`.rbl` blueprints", "cyl", accent=YOURS)
    d.arrow([(100, 352), (100, 272)], "Read RRD footers\nand properties", t=0.45)
    return d


Role = Literal["writer", "querier"]
# What feeds each role, and what it asks for.
FEEDS: dict[Role, tuple[str, str]] = {
    "writer": ("Ingestion workers", "Register URLs"),
    "querier": ("Rerun SDK and Viewer", "Find matching chunks"),
}
LAB = "`lab_runs`\n`field_runs`"
CLIPS = "`training_clips`"
ALL = "`lab_runs`\n`training_clips`\n`field_runs`"
P1, P2 = CLIPS + "\n~Partition 1", CLIPS + "\n~Partition 2"
COLUMN_W = 184
ROW_H = 120  # one process and the gap under it; fits a list of three datasets


def capacity(
    name: str, title: str, columns: list[tuple[Role, list[tuple[str, str]]]], *, starts: tuple[int, ...] = ()
) -> Diagram:
    """
    Writers and queriers of one Rerun DB, in columns.

    Each column is a role and its processes, as (process, datasets). `starts`
    shifts a column down by whole rows, so a compact layout can wrap columns.

    Parameters
    ----------
    name:
        Name of the diagram, which is also its file name.
    title:
        Title of the diagram.
    columns:
        The columns, each a role and its `(process, datasets)` pairs.
    starts:
        Rows to shift each column down by, one entry per column; empty means no shift.
    """
    d = Diagram(name, title)
    width = COLUMN_W * len(columns)
    starts = starts or (0,) * len(columns)
    rows = max(start + len(procs) for start, (_, procs) in zip(starts, columns, strict=True))
    d.group(0, 72, width, 40 + rows * ROW_H, "", accent=RERUN)
    d.label(width - 12, 90, "Rerun DB", anchor="end", tone=RERUN)
    for role, (source, action) in FEEDS.items():
        lanes = [i for i, (r, _) in enumerate(columns) if r == role]
        if not lanes:
            continue
        x0 = lanes[0] * COLUMN_W + 16
        d.node(x0 - 14, 0, 172, NH, source, accent=YOURS)
        d.caption(x0 + 8, 56, action, anchor="start")
        d.line([(x0, 40), (x0, 96)])
        if len(lanes) > 1:
            d.line([(x0, 96), (lanes[-1] * COLUMN_W + 16, 96)])
            d.junction(x0, 96)
        for i in lanes:
            x = i * COLUMN_W + 16
            if lanes[0] < i < lanes[-1]:
                d.junction(x, 96)
            procs = columns[i][1]
            last = starts[i] + len(procs) - 1
            d.line([(x, 96), (x, 112 + last * ROW_H + 44)])
            for k, (process, datasets) in enumerate(procs):
                y = 112 + (starts[i] + k) * ROW_H
                d.arrow([(x, y + 44), (x + 16, y + 44)], tone=RERUN)
                if k < len(procs) - 1:
                    d.junction(x, y + 44)
                d.box(x + 16, y, 148, ROW_H - 16, accent=RERUN)
                d.label(x + 28, y + 18, process)
                d.label(x + 28, y + 40, "Datasets", tone="muted")
                lines = datasets.count("\n") + 1
                d.label(x + 28, y + 50 + 8 * lines, datasets)
    return d


def scaling_small() -> Diagram:
    return capacity(
        "scaling-small",
        "Ingestion workers register URLs. Writer 1 indexes lab_runs, training_clips, and field_runs. The Rerun SDK "
        "and Viewer ask Querier 1 to find matching chunks using the same three dataset indexes. "
        "Both processes run inside Rerun DB.",
        [("writer", [("Writer 1", ALL)]), ("querier", [("Querier 1", ALL)])],
    )


def scaling_reads() -> Diagram:
    return capacity(
        "scaling-reads",
        "The SDK and Viewer query Rerun DB. Either querier can locate matching chunks in lab_runs, training_clips, "
        "or field_runs.",
        [("querier", [("Querier 1", ALL)]), ("querier", [("Querier 2", ALL)])],
    )


def scaling_ingest() -> Diagram:
    return capacity(
        "scaling-ingest",
        "Writer 1 indexes new recordings in lab_runs and field_runs. Writer 2 indexes archived recordings in "
        "training_clips. Querier 1 serves the first two datasets. Queriers 2 and 3 share queries for training_clips.",
        [
            ("writer", [("Writer 1", LAB), ("Writer 2", CLIPS)]),
            ("querier", [("Querier 1", LAB), ("Querier 2", CLIPS), ("Querier 3", CLIPS)]),
        ],
    )


def scaling_partitions() -> Diagram:
    title = (
        "Ingestion workers register recording URLs with Rerun DB. Writer 1 indexes lab_runs and field_runs. "
        "Writer 2 indexes partition 1 of training_clips, and Writer 3 indexes partition 2."
    )
    d = capacity(
        "scaling-partitions",
        title,
        [("writer", [("Writer 1", LAB)]), ("writer", [("Writer 2", P1)]), ("writer", [("Writer 3", P2)])],
    )
    d.compact = capacity(
        "scaling-partitions-compact",
        title,
        [("writer", [("Writer 1", LAB), ("Writer 2", P1)]), ("writer", [("Writer 3", P2)])],
        starts=(0, 1),
    )
    return d


def scaling_concurrent() -> Diagram:
    title = (
        "The SDK and Viewer ask Rerun DB to find matching chunks. Querier 1 serves both lab_runs and field_runs. "
        "For training_clips, queriers 2 and 3 serve partition 1 and queriers 4 and 5 serve partition 2."
    )
    d = capacity(
        "scaling-concurrent",
        title,
        [
            ("querier", [("Querier 1", LAB)]),
            ("querier", [("Querier 2", P1), ("Querier 3", P1)]),
            ("querier", [("Querier 4", P2), ("Querier 5", P2)]),
        ],
    )
    d.compact = capacity(
        "scaling-concurrent-compact",
        title,
        [
            ("querier", [("Querier 1", LAB), ("Querier 2", P1), ("Querier 4", P2)]),
            ("querier", [("Querier 3", P1), ("Querier 5", P2)]),
        ],
        starts=(0, 1),
    )
    return d


def sso_organizations() -> Diagram:
    d = Diagram(
        "sso-organizations",
        "Who manages each part of single sign-on for Rerun DB: your organization manages work accounts and access "
        "to the Rerun app through its identity provider, over SAML or OIDC. WorkOS hosts the SSO connection and "
        "issues access tokens to Rerun clients. Your Rerun DB deployment enforces Reader and Writer permissions.",
    )
    d.group(0, 0, 184, 144, "Your organization", accent=YOURS)
    d.node(12, 32, 160, 100, "Identity provider\n~Manages work\n~accounts and access\n~to the Rerun app")
    d.group(200, 0, 184, 144, "Rerun", accent=RERUN)
    d.node(212, 32, 160, 100, "Your Rerun DB\ndeployment\n~Enforces Reader\n~and Writer\n~permissions", "cyl")
    d.node(32, 208, 320, 64, "WorkOS\n~Hosts your SSO connection and issues\n~access tokens to Rerun clients")
    d.arrow([(92, 144), (92, 208)], "SAML or OIDC", head=False)
    d.arrow([(292, 144), (292, 208)], "WorkOS\naccess token", head=False)
    return d


# Each stage of signing in: name, what it does, its icon (stroke paths on a 24 px grid), and its accent.
SSO_STAGES: tuple[tuple[str, str, tuple[str, ...], str | None], ...] = (
    (
        "Identity provider",
        "Confirms who\nyou are",
        ("M12 2.5 20 6v5c0 5-3.3 8.4-8 10.5C7.3 19.4 4 16 4 11V6z", "m8.5 11.5 2.5 2.5 4.5-5"),
        YOURS,
    ),
    (
        "WorkOS",
        "Issues an access\ntoken to your client",
        ("M4 6h16v4a2 2 0 0 0 0 4v4H4v-4a2 2 0 0 0 0-4z", "M14.5 8.5v1m0 2v1m0 2v1"),
        None,
    ),
    (
        "Viewer, SDK, or CLI",
        "Sends the token\nwith your request",
        ("M4.5 4.5h15a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2h-15a2 2 0 0 1-2-2v-11a2 2 0 0 1 2-2z", "m6 9 3 3-3 3m6 0h4"),
        None,
    ),
    (
        "Rerun DB",
        "Checks read and\nwrite permissions",
        ("M4 5.5a8 3 0 1 0 16 0a8 3 0 1 0-16 0", "M4 5.5v12c0 4 16 4 16 0v-12M4 11.5c0 4 16 4 16 0"),
        RERUN,
    ),
)
SSO_STEP = 176  # from one stage to the next


def sso_login() -> Diagram:
    title = (
        "From company sign-in to a Rerun DB request: your identity provider confirms who you are, WorkOS issues an "
        "access token to your client, the Viewer, SDK, or CLI sends the token with your request, "
        "and Rerun DB checks read and write permissions."
    )
    d = Diagram("sso-login", title)
    compact = Diagram("sso-login-compact", title)
    for i, (name, detail, icon, accent) in enumerate(SSO_STAGES):
        x = i * SSO_STEP
        d.icon(x, 0, icon, accent=accent)
        lines = 1 + detail.count("\n") + 1
        d.label(x, 56 + lines * 8, name + "\n~" + detail.replace("\n", "\n~"))
        y = i * 72
        compact.icon(0, y, icon, accent=accent)
        compact.label(56, y + 20, name + "\n~" + detail.replace("\n", " "))
        if i:
            d.arrow([(x - SSO_STEP + ICON + 8, ICON / 2), (x - 8, ICON / 2)])
            compact.arrow([(ICON / 2, y - 72 + ICON + 4), (ICON / 2, y - 4)])
    d.compact = compact
    return d


# The same interleaved chunks from one segment layer, at every step: path, component, and two rows of
# (capture_time, processing_time, value).
CHUNKS = (
    ("/camera/front", "exposure_ms", ((0, 8, "[3.0]"), (40, 49, "[3.1]"))),
    ("/robot/joints", "angle_rad", ((0, 3, "[0.40]"), (20, 23, "[0.42]"))),
    ("/diagnostics", "voltage", ((0, 5, "[24.5]"), (50, 56, "[24.4]"))),
    ("/camera/front", "exposure_ms", ((80, 109, "[3.1]"), (120, 153, "[3.2]"))),
    ("/robot/joints", "angle_rad", ((40, 45, "[0.44]"), (60, 68, "[0.46]"))),
    ("/diagnostics", "voltage", ((100, 112, "[24.1]"), (150, 162, "[23.8]"))),
)
# Each entity path of the example RRD has its own color, so its chunks can be followed down the table.
ENTITY_TONES = {"/camera/front": "sky", "/robot/joints": "green", "/diagnostics": "yellow"}
COLUMN_EDGES = (8, 120, 252, 364)  # the edges of the three columns of a chunk


def index_coverage(name: str, *, diagnostics: bool, processing: bool) -> Diagram:
    """
    The chunks of one RRD, and which of them a dataset index covers, on which timelines.

    An indexed chunk is drawn in the color of its entity path, with its indexed
    timelines inside an outline. A chunk outside the index is muted and has a
    dashed outline, and says so.

    Parameters
    ----------
    name:
        Name of the diagram, which is also its file name.
    diagnostics:
        Whether the `/diagnostics` chunk is covered by the index.
    processing:
        Whether `processing_time` is indexed in addition to `capture_time`.
    """
    timelines = "capture_time and processing_time" if processing else "capture_time"
    chunks = []
    for i, (path, component, rows) in enumerate(CHUNKS):
        indexed = diagnostics or path != "/diagnostics"
        values = "; ".join(f"captured at {a} ms, processed at {b} ms, {component} {v}" for a, b, v in rows)
        chunks.append(
            f"Chunk {i + 1}, {path}, {f'indexed on {timelines}' if indexed else 'outside the index'}: {values}."
        )
    d = Diagram(
        name,
        "Example RRD, segment layer base, with its temporal chunks in file order and two rows of each. "
        "Times are milliseconds after 12:00:00 UTC. " + " ".join(chunks),
    )
    d.node(0, 0, 372, 664, "", "page")
    d.label(12, 20, "Example RRD")
    d.label(360, 20, "Segment layer `base`", anchor="end", tone="muted")
    edges = COLUMN_EDGES
    for i, (path, component, rows) in enumerate(CHUNKS):
        y = 40 + i * 98
        indexed = diagnostics or path != "/diagnostics"
        text = "text" if indexed else "muted"
        tone = ENTITY_TONES[path] if indexed else "muted"
        d.box(8, y, 356, 88, tight=True, dashed=not indexed, accent=tone if indexed else None)
        name = f"`{{{tone}:{path}}}`" if indexed else f"`{path}`"
        d.label(20, y + 13, f"Chunk {i + 1}  {name}", tone=text)
        d.label(352, y + 13, "Indexed" if indexed else "Outside the index", anchor="end", tone=tone)
        for yy in (26, 48, 68):
            d.line([(8, y + yy), (364, y + yy)], "muted")
        for x in edges[1:3]:
            d.line([(x, y + 26), (x, y + 88)], "muted")
        heads = (
            ("capture_time", tone),
            ("processing_time", tone if processing else "muted"),
            (component, text),
        )
        for j, (field, tone) in enumerate(heads):
            cx = (edges[j] + edges[j + 1]) / 2
            d.label(cx, y + 37, f"`{field}`", anchor="middle", tone=tone)
            for k, row in enumerate(rows):
                d.label(cx, y + 58 + k * 20, str(row[j]), anchor="middle", tone="muted")
        if indexed:
            right = edges[2] if processing else edges[1]
            d.box(8, y + 26, right - 8, 62, tight=True, accent=tone)
    d.label(186, 640, "Times are milliseconds after 12:00:00 UTC", anchor="middle", tone="muted")
    return d


DB_DIAGRAMS: list[Callable[[], Diagram]] = [
    recording_flow,
    sdk_and_db,
    object_stores,
    db_architecture,
    scaling_components,
    scaling_small,
    scaling_reads,
    scaling_ingest,
    scaling_partitions,
    scaling_concurrent,
    sso_organizations,
    sso_login,
    partial(index_coverage, "index-default", diagnostics=True, processing=True),
    partial(index_coverage, "index-capture", diagnostics=False, processing=False),
    partial(index_coverage, "index-processing", diagnostics=False, processing=True),
    # The same coverage as the default: the page shows that restoring the default policy restores it.
    partial(index_coverage, "index-restored", diagnostics=True, processing=True),
]
