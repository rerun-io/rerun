---
title: Onboarding
order: 50
description: Connect your team and its object storage to Rerun DB, then register and open your first recording
---

To get started, [get in touch with Rerun](https://5li7zhj98k8.typeform.com/to/a5XDpBkZ?typeform-source=docs).
It helps to bring a sample recording, the provider and region of your bucket, and the contact who manages sign-in for your team.

1. **Choose a region and an initial workload.**
   Tell us where your recordings live, how quickly new data arrives, and what you want to do with it first.
   We’ll choose a [region near your data](overview.md#regions-and-data-residency) and [size your deployment](scaling.md#sizing-your-deployment) with you.
2. **Connect storage and sign-in.**
   Rerun provisions your deployment and gives you its URL and the identity to grant access to your recordings.
   Your storage administrator [grants bucket access](object-stores.md).
   Your identity administrator will be invited to provide the settings Rerun needs to [configure single sign-on](users-and-access.md).
3. **Try one recording.**
   Use an account with write access to [register your first recording](#run-the-examples-on-rerun-db) and check that it plays in the Viewer.

<a id="connect-to-hub"></a>

## Connect to Rerun DB

To sign in from a browser, open the Web Viewer URL your team receives during onboarding.
If that URL is `https://example.cloud.rerun.io`, the SDK and native Viewer use `rerun://api.example.cloud.rerun.io`.
Replace `example` with your deployment name in the commands and code below.

The `rerun` command comes with both the [standalone Viewer](../getting-started/install-rerun.md#viewer) and the Python SDK.
For the Python examples, install the SDK with catalog support in your Python environment:

```sh
pip install 'rerun-sdk[catalog]'
```

Follow the [Python example below](#run-the-examples-on-rerun-db) to sign in and register a recording.
The SDK and native Viewer share credentials on your workstation.

To open the native Viewer from a terminal, run these commands.

```sh
rerun auth login
rerun "rerun://api.example.cloud.rerun.io"
```

For CI and other unattended jobs, see [Users and access](users-and-access.md).

<a id="run-the-examples-on-hub"></a>

## Run the examples on Rerun DB

For examples that start [Rerun DB Local](../manage/rerun-db-local.md) on your laptop, connect to your [deployment URL](#connect-to-rerun-db) to use the same dataset API.
Choose a new dataset name and replace the example object URL with the URL of a recording your deployment can read.
To upload a recording from your machine instead, [write it to the dataset](../manage/write-data.md).

If sign-in is needed, `rr.login()` prints a URL and a code.
Open the URL in your browser and confirm the code.

snippet: howto/get_data_out[rerun_db_onboarding]

The summary shows the segments, layers, and timelines you can query.
When you are ready to add more recordings, see [Register a batch and retry failures](../manage/register-recordings.md#register-a-batch-and-retry-failures).

## Open your first recording

Open your deployment in the Web Viewer and select the dataset you just created (`first_recordings` in the example).
On the **Segments** tab, open your recording and scrub the timeline to check playback.
In this [ARKitScenes room scan](https://rerun.com/blog/arkitscenes-data-layer), scrubbing moves the camera images, depth map, and motion sensor plots to the same point in time.

<picture>
  <img src="https://static.rerun.io/onboarding_arkitscenes/ce42b154cc13b395fb7f189fd307b246d03ec618/full.png" alt="An ARKitScenes recording open in the Rerun Viewer, with a 3D room scan on the left, cameras and depth on the right, and motion sensor plots above the timeline.">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/onboarding_arkitscenes/ce42b154cc13b395fb7f189fd307b246d03ec618/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/onboarding_arkitscenes/ce42b154cc13b395fb7f189fd307b246d03ec618/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/onboarding_arkitscenes/ce42b154cc13b395fb7f189fd307b246d03ec618/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/onboarding_arkitscenes/ce42b154cc13b395fb7f189fd307b246d03ec618/1200w.png">
</picture>

From here, you can use [dataframe queries](../process/dataframe-queries.md), share [segment URLs](../process/segment_url.md), or read batches with the [training dataloader](../train/dataloader.md).
