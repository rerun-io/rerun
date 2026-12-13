---
title: Audio view guide
description: Listen to audio and inspect its waveform
hidden: true
---

Use an audio view to inspect an audio asset's waveform and play it back.
It is useful for relating sounds to events in other views.
Audio plays with a temporal timeline, starting at the time the asset was logged.

## Data for this view

Log an [`AssetAudio`](../archetypes/asset_audio.md) at the time playback should start on a temporal timeline.
Supported files include `.aac`, `.flac`, `.m4a`, `.mp3`, `.ogg`, and `.wav`.

## Configure the view

Use the view's playback settings to control volume and muting.
See [Properties](../views/audio_view.md#properties) for the settings.

## Limitations

Raw PCM streaming is not supported; encode samples as WAV first.
To plot the signal, log it as [`Scalars`](../archetypes/scalars.md).

## Related

See [Navigate a recording layout](../../../visualize/inspect-recordings.md#navigate-a-recording-layout) and [Configure a recording layout from code](../../../visualize/inspect-recordings.md#configure-a-recording-layout-from-code).
