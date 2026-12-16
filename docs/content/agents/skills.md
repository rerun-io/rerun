---
title: Skills
order: 400
description: Install Rerun skills that teach coding agents to convert MCAP files, design blueprints, and query datasets
keywords: agent, AI, LLM, Claude, Codex, skills
---

Rerun skills teach coding agents tasks such as converting MCAP files, designing blueprints, and querying datasets from Python. With Node.js installed, run the following command and choose the skills you want.

```sh
npx skills add rerun-io/rerun
```

Browse the [full list of Rerun skills](https://github.com/rerun-io/rerun/tree/main/skills).

## DataFusion skill

The Rerun skill for catalog queries builds on the DataFusion Python skill, which covers the DataFrame API, SQL, and expressions.
If you query datasets, install it alongside the Rerun skills:

```sh
npx skills add apache/datafusion-python
```
