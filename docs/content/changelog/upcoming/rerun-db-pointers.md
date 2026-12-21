---
title: Pointers to Rerun DB, and Rerun DB Local usage events
type: misc
---

The **Connect to Rerun DB** dialog links to Rerun DB when you are not logged in and have no server added, and Rerun DB Local logs a pointer to Rerun DB when a registration grows its catalog past 10,000 segments.
The Viewer and Rerun DB Local also send three new anonymous usage events: a click on that link, server start with whether it listens beyond localhost, and catalog size at 100, 1,000, 10,000, 100,000, and 1,000,000 segments.
These events tell us how large Rerun DB Local catalogs get and how often a server is shared, so we know where to focus work on Rerun DB Local and Rerun DB.
Turn them off with `rerun analytics disable`.
