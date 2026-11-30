---
title: Catalog requests retry transient failures
type: misc
---

The Viewer and SDKs now retry catalog requests for up to 10 seconds on network failures, or when the server is restarting or overloaded.
Only requests that are safe to repeat are retried.
