---
title: "64-bit integers in viewer-control JSON are decimal strings"
type: breaking
---

Viewer-control JSON responses, including MCP tool results, now return protobuf 64-bit integers as decimal strings: for example, `"sequence": "7"` instead of `"sequence": 7`.
Parse these fields with an exact integer type such as JavaScript's `BigInt` before doing arithmetic.
The JavaScript web viewer accepts a safe integer `number`, a `bigint`, or a decimal string for timeline times and log cursors, and still returns `bigint` values for these fields.
Typed Python viewer APIs still return `int` values.
Raw viewer-control JSON requests, including [MCP tool calls](../agents/mcp.md), still accept numbers as well as decimal strings.
