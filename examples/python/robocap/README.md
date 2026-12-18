<!--[metadata]
title = "RoboCap: from head-worn capture to an on-device hand detector"
steps = ["collect", "prepare", "train", "evaluate"]
description = "A six-camera head-worn rig, and one Rerun catalog: ingest sessions, add head pose, choose a training set, train the hand models, gate them on held-out scenes, and run them live on the cap."
tags = ["3D", "Video", "Egocentric", "SLAM", "Keypoint detection", "Object detection", "Dataset", "Server", "Live", "Hugging Face"]
source = "https://github.com/rerun-io/examples-monorepo"
thumbnail = "https://static.rerun.io/robocap_thumbnail/0d8217dbebddd2651f230cb0dd199184b1d00eb9/full.png"
thumbnail_dimensions = [768, 576]
preview_rrd_url = "https://huggingface.co/datasets/pablovela5620/rrd-examples/resolve/main/robocap-gsi-preview-0.44.rrd"
-->

<!--rcf:STYLE-->
<style>
.rcf-t{display:flex;align-items:center;justify-content:center;flex:none;width:38px;height:38px;box-sizing:border-box;border:1px solid var(--color-border-strong, oklch(0.371 0 0));border-radius:9px;background:var(--color-bg, oklch(0.1 0 0));color:var(--color-fg, oklch(0.97 0 0))}
.rcf-s{font-size:12px;color:var(--color-muted, oklch(0.708 0 0))}
.rcf-stats{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:8px;margin:16px 0;padding:0;list-style:none}
.rcf-stat{display:flex;flex-direction:column;gap:2px;padding:10px 12px;border:1px solid var(--color-border-strong, oklch(0.371 0 0));border-radius:10px;background:var(--color-code-bg, oklch(0.145 0 0))}
.rcf-v{font-size:22px;line-height:26px;font-weight:600;color:var(--color-fg, oklch(0.97 0 0))}
.rcf-strip{display:grid;grid-template-columns:repeat(3,1fr);gap:6px;margin:8px 0 20px;padding:0;list-style:none}
.rcf-strip a{display:flex;align-items:center;gap:8px;min-height:44px;box-sizing:border-box;padding:4px 8px 4px 4px;border:1px solid var(--color-border-strong, oklch(0.371 0 0));border-radius:10px;color:var(--color-muted, oklch(0.708 0 0));text-decoration:none;font-size:12.5px;line-height:15px}
.rcf-strip .rcf-t{width:34px;height:34px;color:var(--color-muted, oklch(0.708 0 0))}
.rcf-strip a.rcf-on{background:var(--color-code-bg, oklch(0.145 0 0));color:var(--color-fg, oklch(0.97 0 0));border-color:var(--color-fg, oklch(0.97 0 0))}
.rcf-strip a.rcf-on .rcf-t{color:var(--color-fg, oklch(0.97 0 0))}
@media (min-width:600px) and (max-width:999px){.rcf-strip{grid-template-columns:repeat(6,1fr)}
.rcf-strip a{flex-direction:column;justify-content:center;text-align:center;padding:6px 4px;gap:4px}
@media (min-width:1000px){.rcf-strip{grid-template-columns:repeat(6,1fr)}
.rcf-strip a{flex-direction:column;justify-content:center;text-align:center;padding:6px 4px;gap:4px}
</style>
<!--/rcf:STYLE-->

[RoboCap](https://www.gsi.company/blogs/robocap-10k) from GSI is a head-worn capture rig with six fisheye cameras, three IMUs, and an ARM computer with an NPU.
This example follows its data around one loop: get data in, add labels, choose a training set, train hand models, validate on held-out scenes, and run live inference on the cap.
Every step reads and writes to the same Rerun DB Local instance, in one format from capture to training.
Each step adds its result as a new [layer](https://rerun.com/docs/manage/layers) on the same segments, without exporting or copying data.
Every score points back to frames you can open in the Rerun viewer.

<video width="100%" autoplay loop muted controls playsinline poster="https://static.rerun.io/a45b9f624b4d34ddcae9243f444a59e8bbcd815f_robocap-gsi-hero.webp">
    <source src="https://static.rerun.io/7467de4aaf89aabf6398c4d54499e46432b3448e_robocap-gsi-hero.mp4" type="video/mp4" />
</video>

```agent-prompt
```

Copy a prompt for your coding agent to download an episode of GSI's public RoboCap-10k release, convert it and register it in a Rerun DB Local instance on your own Linux machine.
It needs no GPU.

<!--rcf:STRIP-->
<ul class="rcf-strip" aria-label="The six steps of the RoboCap loop, linked to their sections">
<li>
<a href="#1-collect-get-sessions-into-rerun-db-local">
<span class="rcf-t">
<svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M15 10l4.553 -2.276a1 1 0 0 1 1.447 .894v6.764a1 1 0 0 1 -1.447 .894l-4.553 -2.276v-4" /><path d="M3 8a2 2 0 0 1 2 -2h8a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-8a2 2 0 0 1 -2 -2l0 -8" />
</svg>
</span>
<span>1 · Collect</span>
</a>
</li>
<li>
<a href="#2-prepare-head-pose-and-hand-labels">
<span class="rcf-t">
<svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M3 19a2 2 0 1 0 4 0a2 2 0 0 0 -4 0" /><path d="M19 7a2 2 0 1 0 0 -4a2 2 0 0 0 0 4" /><path d="M11 19h5.5a3.5 3.5 0 0 0 0 -7h-8a3.5 3.5 0 0 1 0 -7h4.5" />
</svg>
</span>
<span>2 · Prepare</span>
</a>
</li>
<li>
<a href="#3-curate-choose-what-to-train-on">
<span class="rcf-t">
<svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M4 4h16v2.172a2 2 0 0 1 -.586 1.414l-4.414 4.414v7l-6 2v-8.5l-4.48 -4.928a2 2 0 0 1 -.52 -1.345v-2.227" />
</svg>
</span>
<span>3 · Curate</span>
</a>
</li>
<li>
<a href="#4-train-the-hand-models-read-from-rerun-db-local">
<span class="rcf-t">
<svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M22 9l-10 -4l-10 4l10 4l10 -4v6" /><path d="M6 10.6v5.4a6 3 0 0 0 12 0v-5.4" />
</svg>
</span>
<span>4 · Train</span>
</a>
</li>
<li>
<a href="#5-evaluate-two-gates-before-the-cap">
<span class="rcf-t">
<svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M11 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0" /><path d="M7 12a5 5 0 1 0 10 0a5 5 0 1 0 -10 0" /><path d="M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0" />
</svg>
</span>
<span>5 · Evaluate</span>
</a>
</li>
<li>
<a href="#6-deploy-slam-and-hands-on-the-cap">
<span class="rcf-t">
<svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M18.364 19.364a9 9 0 1 0 -12.728 0" /><path d="M15.536 16.536a5 5 0 1 0 -7.072 0" /><path d="M11 13a1 1 0 1 0 2 0a1 1 0 1 0 -2 0" />
</svg>
</span>
<span>6 · Deploy</span>
</a>
</li>
</ul>
<!--/rcf:STRIP-->

## 1. Collect: get sessions into Rerun DB Local

Sessions come from three sources: the cap's own recorder, `robocap-recorder` on the cap, and GSI's public RoboCap-10k release.
A converter puts every session into the entity layout `/world/rig_00/cam_NN/…`.
It registers each session as one [segment](https://rerun.com/docs/manage/properties-and-segments) in a Rerun DB Local dataset.
The converter copies the recorded video with no re-encoding.
This is the only conversion in the loop.

The GSI episode from the video above, `gsi-robocap__ep_e0fed0305fafd7b8da0fff40`, opened from Rerun DB Local:

<picture>
  <img src="https://static.rerun.io/robocap_gsi_segment/637fa1f07d4a2958bef23b74544d9f847252eabd/full.webp" alt="A GSI RoboCap-10k episode opened from Rerun DB Local: the head path and both hands in 3D, the task captions, and the six cameras with the hand labels">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/robocap_gsi_segment/637fa1f07d4a2958bef23b74544d9f847252eabd/480w.webp">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/robocap_gsi_segment/637fa1f07d4a2958bef23b74544d9f847252eabd/768w.webp">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/robocap_gsi_segment/637fa1f07d4a2958bef23b74544d9f847252eabd/1024w.webp">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/robocap_gsi_segment/637fa1f07d4a2958bef23b74544d9f847252eabd/1200w.webp">
</picture>

The segment table lists every episode with a preview, its task, and its caption.
Step 3 queries this table to choose training data.

<picture>
  <img loading="lazy" src="https://static.rerun.io/robocap_gsi_catalog_table/01bfe829a526eff5ef48dc2188d6d5e096dda7ff/full.webp" alt="The gsi-robocap dataset in Rerun DB Local: one segment with a preview, its task and its caption">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/robocap_gsi_catalog_table/01bfe829a526eff5ef48dc2188d6d5e096dda7ff/480w.webp">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/robocap_gsi_catalog_table/01bfe829a526eff5ef48dc2188d6d5e096dda7ff/768w.webp">
</picture>

The converters are in [`packages/dataforge`](https://github.com/rerun-io/examples-monorepo/tree/main/packages/dataforge).

## 2. Prepare: head pose and hand labels

Other tools add head pose and hand labels later as separate layers on the same segment.
[slam-rs](https://github.com/rerun-io/examples-monorepo/tree/main/packages/slam-rs) reads a session's cameras and IMU from Rerun DB Local and writes the head pose as a `slam_rs` layer.
GSI episodes include their own head pose as a `pose` layer.
Running a tool again replaces only its own layer and leaves the base recording unchanged.

<picture>
  <img src="https://static.rerun.io/robocap_gsi_head_pose_3d/f66ba344c7632fc4e120e633bd387a7bf4984a8f/full.webp" alt="The GSI episode in 3D: the head path, the six camera frusta on the rig and both hand meshes">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/robocap_gsi_head_pose_3d/f66ba344c7632fc4e120e633bd387a7bf4984a8f/480w.webp">
</picture>

Step 4 trains on two hand-label layers in GSI RoboCap-10k and Gen-HumanEgo episodes: `projections` (hand keypoints in each camera) and `hand_mesh`.
Each layer opens over the video, so you can spot bad labels before training.

<picture>
  <img loading="lazy" src="https://static.rerun.io/robocap_gsi_label_layers/f300a424504fdb336b1c6b989716f79b7828283c/full.webp" alt="Four cameras of the GSI episode with the hand meshes and keypoints of its label layers drawn into each one">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/robocap_gsi_label_layers/f300a424504fdb336b1c6b989716f79b7828283c/480w.webp">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/robocap_gsi_label_layers/f300a424504fdb336b1c6b989716f79b7828283c/768w.webp">
</picture>

## 3. Curate: choose what to train on

You choose training data by querying the segment table, not by copying data.
Episodes from the same scene look alike, so step 5 uses whole held-out scenes.
The query holds out 17 of GSI's scenes (173 episodes) using their `hf_shard` segment property.
The training query keeps all the other episodes that have the label layers, including episodes registered later.
A [`Curation`](https://rerun.com/docs/train/spans) sets which frames each segment supplies (about 3 per second), so every run reads the same frames.

Each batch is half GSI RoboCap-10k and half Gen-HumanEgo:

<!--rcf:S3_MIX-->
<ul class="rcf-stats" aria-label="The training set">
<li class="rcf-stat">
<span class="rcf-v">3,937</span>
<span class="rcf-s">GSI RoboCap-10k training episodes</span>
</li>
<li class="rcf-stat">
<span class="rcf-v">1.54 M</span>
<span class="rcf-s">GSI camera images sampled</span>
</li>
<li class="rcf-stat">
<span class="rcf-v">795</span>
<span class="rcf-s">Gen-HumanEgo training episodes</span>
</li>
<li class="rcf-stat">
<span class="rcf-v">703 k</span>
<span class="rcf-s">Gen-HumanEgo camera images sampled</span>
</li>
</ul>
<!--/rcf:S3_MIX-->

The training query is `training_segments` in [`packages/handtrack`](https://github.com/rerun-io/examples-monorepo/tree/main/packages/handtrack).

## 4. Train: the hand models read from Rerun DB Local

The cap runs two small hand models.
DetNet-F finds the hands in each camera.
KeyNet-F places keypoints in each hand crop.
The trainer reads the segment IDs, frame ranges, labels, and video of steps 2 and 3 directly from Rerun DB Local with Rerun's [dataloader](https://rerun.com/docs/train/dataloader).

One GPU trained mix-2 on this mix in one night.
The trainer is `tools/train.py` in [`packages/handtrack`](https://github.com/rerun-io/examples-monorepo/tree/main/packages/handtrack).

## 5. Evaluate: two gates before the cap

A new model goes to the cap only if it passes two gates on the held-out scenes from step 3.
The crop gate scores every checkpoint on crops of held-out frames and picks one.
The tracker gate runs the cap's hand tracker with the new model on 16 held-out clips.
It decides, because it is closest to how the cap runs.

At the crop gate, mix-2 beat the earlier models:

<!--rcf:S5_CROP-->
<ul class="rcf-stats" aria-label="Crop gate, held-out GSI episodes">
<li class="rcf-stat">
<span class="rcf-v">0.25 → 0.34</span>
<span class="rcf-s">DetNet-F recall at IoU 0.5, mix-1 → mix-2</span>
</li>
<li class="rcf-stat">
<span class="rcf-v">133 → 37</span>
<span class="rcf-s">false alarms per 1,000 hand-free images</span>
</li>
<li class="rcf-stat">
<span class="rcf-v">4.1 → 2.1 px</span>
<span class="rcf-s">KeyNet-F keypoint error, shipped → mix-2</span>
</li>
</ul>
<!--/rcf:S5_CROP-->

At the tracker gate, mix-2 lost:

<!--rcf:S5_TRACKER-->
<ul class="rcf-stats" aria-label="Tracker gate, 16 held-out GSI clips">
<li class="rcf-stat">
<span class="rcf-v">22.8 mm</span>
<span class="rcf-s">mean keypoint error, shipped KeyNet-F</span>
</li>
<li class="rcf-stat">
<span class="rcf-v">41.1 mm</span>
<span class="rcf-s">mean keypoint error, mix-2</span>
</li>
<li class="rcf-stat">
<span class="rcf-v">4.6 → 23.8</span>
<span class="rcf-s">hand swaps per minute, shipped → mix-2</span>
</li>
</ul>
<!--/rcf:S5_TRACKER-->

So the cap keeps its shipped models.
The crop gate gives each model a clean hand crop.
The tracker cuts its own tighter crops and fits the hand in 3D.
Most of the extra error was in 3D.

Every miss is a frame you can open.
The evaluation writes each model's misses and false alarms to an `.rrd` file, with all model boxes on the full camera image.
Green shows the box around GSI's joints, red shows mix-1, and blue shows mix-2.
On the left, mix-1 boxes a phone and misses the raised hand, while mix-2 finds both hands.
On the right, mix-1 finds a hand where there is none.

<picture>
  <img src="https://static.rerun.io/robocap_gsi_detnet_misses/bf47c66615a6fba26cf858f15a825f6590f46059/full.webp" alt="Two held-out GSI camera frames with the truth boxes in green, mix-1 in red and mix-2 in blue: mix-1 misses a hand on the left, and boxes a machine on the right">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/robocap_gsi_detnet_misses/bf47c66615a6fba26cf858f15a825f6590f46059/480w.webp">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/robocap_gsi_detnet_misses/bf47c66615a6fba26cf858f15a825f6590f46059/768w.webp">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/robocap_gsi_detnet_misses/bf47c66615a6fba26cf858f15a825f6590f46059/1024w.webp">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/robocap_gsi_detnet_misses/bf47c66615a6fba26cf858f15a825f6590f46059/1200w.webp">
</picture>

The evaluation scores KeyNet-F the same way on crops of the held-out hands.
Green shows GSI's joints, red shows the shipped KeyNet-F, and blue shows mix-2.
Hand 6 is turned in its crop: the shipped KeyNet-F is far off, and mix-2 is not.

<picture>
  <img loading="lazy" src="https://static.rerun.io/robocap_gsi_keynet_crops/ed53beb7773b20fe6c06ad0a282afacb848ee69e/full.webp" alt="Six KeyNet-F crops of held-out GSI hands with hand skeletons: the true joints in green, the shipped KeyNet-F in red and mix-2 in blue">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/robocap_gsi_keynet_crops/ed53beb7773b20fe6c06ad0a282afacb848ee69e/480w.webp">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/robocap_gsi_keynet_crops/ed53beb7773b20fe6c06ad0a282afacb848ee69e/768w.webp">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/robocap_gsi_keynet_crops/ed53beb7773b20fe6c06ad0a282afacb848ee69e/1024w.webp">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/robocap_gsi_keynet_crops/ed53beb7773b20fe6c06ad0a282afacb848ee69e/1200w.webp">
</picture>

The gates are `tools/detector_eval.py`, `tools/keynet_eval.py`, and `tools/run_pipeline.py` in [`packages/handtrack`](https://github.com/rerun-io/examples-monorepo/tree/main/packages/handtrack).

## 6. Deploy: SLAM and hands on the cap

[`robocap-live`](https://github.com/rerun-io/examples-monorepo/tree/main/packages/robocap-live) runs on the cap.
It captures the six cameras, tracks the head with slam-rs, and tracks both hands with DetNet-F and KeyNet-F.
It streams the output and stage times to the Rerun viewer.
Any slow stage or lost track appears on the frame where it happens.
On the cap's NPU, DetNet-F takes 2.75 ms for one camera image, and KeyNet-F takes 2.8 ms for four hand crops.
With `--save`, `robocap-live` also writes the stream to an `.rrd` file in the step 1 layout.

## Run it yourself

Everything here runs on open-source [Rerun DB Local](https://rerun.com/docs/manage/rerun-db-local) (`rerun server`).
The code is in the [examples-monorepo](https://github.com/rerun-io/examples-monorepo).
Four parts run on public data without a RoboCap:
* step 1, on one episode of GSI's public RoboCap-10k release;
* the head-pose layer of step 2, the cap's hand pipeline of step 5, and the replay of step 6, on RoboCap sample sessions that Rerun publishes for this example.

Steps 3, 4, and the step 5 scores need the GSI RoboCap-10k and Gen-HumanEgo datasets in Rerun DB Local.

<ul aria-label="Requirements" style="display:flex;flex-wrap:wrap;gap:6px;list-style:none;margin:20px 0 0;padding:0">
<li style="display:flex;align-items:center;gap:7px;min-height:32px;box-sizing:border-box;margin:0;padding:5px 8px;border:1px solid var(--color-border-strong, oklch(0.371 0 0));border-radius:4px;background:var(--color-code-bg, oklch(0.145 0 0));color:var(--color-fg, oklch(0.97 0 0));text-decoration:none">
<svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="currentColor" style="display:block;flex:none;color:var(--color-muted, oklch(0.708 0 0))">
<path d="M12.504 0c-.155 0-.315.008-.48.021-4.226.333-3.105 4.807-3.17 6.298-.076 1.092-.3 1.953-1.05 3.02-.885 1.051-2.127 2.75-2.716 4.521-.278.832-.41 1.684-.287 2.489a.424.424 0 00-.11.135c-.26.268-.45.6-.663.839-.199.199-.485.267-.797.4-.313.136-.658.269-.864.68-.09.189-.136.394-.132.602 0 .199.027.4.055.536.058.399.116.728.04.97-.249.68-.28 1.145-.106 1.484.174.334.535.47.94.601.81.2 1.91.135 2.774.6.926.466 1.866.67 2.616.47.526-.116.97-.464 1.208-.946.587-.003 1.23-.269 2.26-.334.699-.058 1.574.267 2.577.2.025.134.063.198.114.333l.003.003c.391.778 1.113 1.132 1.884 1.071.771-.06 1.592-.536 2.257-1.306.631-.765 1.683-1.084 2.378-1.503.348-.199.629-.469.649-.853.023-.4-.2-.811-.714-1.376v-.097l-.003-.003c-.17-.2-.25-.535-.338-.926-.085-.401-.182-.786-.492-1.046h-.003c-.059-.054-.123-.067-.188-.135a.357.357 0 00-.19-.064c.431-1.278.264-2.55-.173-3.694-.533-1.41-1.465-2.638-2.175-3.483-.796-1.005-1.576-1.957-1.56-3.368.026-2.152.236-6.133-3.544-6.139zm.529 3.405h.013c.213 0 .396.062.584.198.19.135.33.332.438.533.105.259.158.459.166.724 0-.02.006-.04.006-.06v.105a.086.086 0 01-.004-.021l-.004-.024a1.807 1.807 0 01-.15.706.953.953 0 01-.213.335.71.71 0 00-.088-.042c-.104-.045-.198-.064-.284-.133a1.312 1.312 0 00-.22-.066c.05-.06.146-.133.183-.198.053-.128.082-.264.088-.402v-.02a1.21 1.21 0 00-.061-.4c-.045-.134-.101-.2-.183-.333-.084-.066-.167-.132-.267-.132h-.016c-.093 0-.176.03-.262.132a.8.8 0 00-.205.334 1.18 1.18 0 00-.09.4v.019c.002.089.008.179.02.267-.193-.067-.438-.135-.607-.202a1.635 1.635 0 01-.018-.2v-.02a1.772 1.772 0 01.15-.768c.082-.22.232-.406.43-.533a.985.985 0 01.594-.2zm-2.962.059h.036c.142 0 .27.048.399.135.146.129.264.288.344.465.09.199.14.4.153.667v.004c.007.134.006.2-.002.266v.08c-.03.007-.056.018-.083.024-.152.055-.274.135-.393.2.012-.09.013-.18.003-.267v-.015c-.012-.133-.04-.2-.082-.333a.613.613 0 00-.166-.267.248.248 0 00-.183-.064h-.021c-.071.006-.13.04-.186.132a.552.552 0 00-.12.27.944.944 0 00-.023.33v.015c.012.135.037.2.08.334.046.134.098.2.166.268.01.009.02.018.034.024-.07.057-.117.07-.176.136a.304.304 0 01-.131.068 2.62 2.62 0 01-.275-.402 1.772 1.772 0 01-.155-.667 1.759 1.759 0 01.08-.668 1.43 1.43 0 01.283-.535c.128-.133.26-.2.418-.2zm1.37 1.706c.332 0 .733.065 1.216.399.293.2.523.269 1.052.468h.003c.255.136.405.266.478.399v-.131a.571.571 0 01.016.47c-.123.31-.516.643-1.063.842v.002c-.268.135-.501.333-.775.465-.276.135-.588.292-1.012.267a1.139 1.139 0 01-.448-.067 3.566 3.566 0 01-.322-.198c-.195-.135-.363-.332-.612-.465v-.005h-.005c-.4-.246-.616-.512-.686-.71-.07-.268-.005-.47.193-.6.224-.135.38-.271.483-.336.104-.074.143-.102.176-.131h.002v-.003c.169-.202.436-.47.839-.601.139-.036.294-.065.466-.065zm2.8 2.142c.358 1.417 1.196 3.475 1.735 4.473.286.534.855 1.659 1.102 3.024.156-.005.33.018.513.064.646-1.671-.546-3.467-1.089-3.966-.22-.2-.232-.335-.123-.335.59.534 1.365 1.572 1.646 2.757.13.535.16 1.104.021 1.67.067.028.135.06.205.067 1.032.534 1.413.938 1.23 1.537v-.043c-.06-.003-.12 0-.18 0h-.016c.151-.467-.182-.825-1.065-1.224-.915-.4-1.646-.336-1.77.465-.008.043-.013.066-.018.135-.068.023-.139.053-.209.064-.43.268-.662.669-.793 1.187-.13.533-.17 1.156-.205 1.869v.003c-.02.334-.17.838-.319 1.35-1.5 1.072-3.58 1.538-5.348.334a2.645 2.645 0 00-.402-.533 1.45 1.45 0 00-.275-.333c.182 0 .338-.03.465-.067a.615.615 0 00.314-.334c.108-.267 0-.697-.345-1.163-.345-.467-.931-.995-1.788-1.521-.63-.4-.986-.87-1.15-1.396-.165-.534-.143-1.085-.015-1.645.245-1.07.873-2.11 1.274-2.763.107-.065.037.135-.408.974-.396.751-1.14 2.497-.122 3.854a8.123 8.123 0 01.647-2.876c.564-1.278 1.743-3.504 1.836-5.268.048.036.217.135.289.202.218.133.38.333.59.465.21.201.477.335.876.335.039.003.075.006.11.006.412 0 .73-.134.997-.268.29-.134.52-.334.74-.4h.005c.467-.135.835-.402 1.044-.7zm2.185 8.958c.037.6.343 1.245.882 1.377.588.134 1.434-.333 1.791-.765l.211-.01c.315-.007.577.01.847.268l.003.003c.208.199.305.53.391.876.085.4.154.78.409 1.066.486.527.645.906.636 1.14l.003-.007v.018l-.003-.012c-.015.262-.185.396-.498.595-.63.401-1.746.712-2.457 1.57-.618.737-1.37 1.14-2.036 1.191-.664.053-1.237-.2-1.574-.898l-.005-.003c-.21-.4-.12-1.025.056-1.69.176-.668.428-1.344.463-1.897.037-.714.076-1.335.195-1.814.12-.465.308-.797.641-.984l.045-.022zm-10.814.049h.01c.053 0 .105.005.157.014.376.055.706.333 1.023.752l.91 1.664.003.003c.243.533.754 1.064 1.189 1.637.434.598.77 1.131.729 1.57v.006c-.057.744-.48 1.148-1.125 1.294-.645.135-1.52.002-2.395-.464-.968-.536-2.118-.469-2.857-.602-.369-.066-.61-.2-.723-.4-.11-.2-.113-.602.123-1.23v-.004l.002-.003c.117-.334.03-.752-.027-1.118-.055-.401-.083-.71.043-.94.16-.334.396-.4.69-.533.294-.135.64-.202.915-.47h.002v-.002c.256-.268.445-.601.668-.838.19-.201.38-.336.663-.336zm7.159-9.074c-.435.201-.945.535-1.488.535-.542 0-.97-.267-1.28-.466-.154-.134-.28-.268-.373-.335-.164-.134-.144-.333-.074-.333.109.016.129.134.199.2.096.066.215.2.36.333.292.2.68.467 1.167.467.485 0 1.053-.267 1.398-.466.195-.135.445-.334.648-.467.156-.136.149-.267.279-.267.128.016.034.134-.147.332a8.097 8.097 0 01-.69.468zm-1.082-1.583V5.64c-.006-.02.013-.042.029-.05.074-.043.18-.027.26.004.063 0 .16.067.15.135-.006.049-.085.066-.135.066-.055 0-.092-.043-.141-.068-.052-.018-.146-.008-.163-.065zm-.551 0c-.02.058-.113.049-.166.066-.047.025-.086.068-.14.068-.05 0-.13-.02-.136-.068-.01-.066.088-.133.15-.133.08-.031.184-.047.259-.005.019.009.036.03.03.05v.02h.003z"/>
</svg>
<span style="display:flex;flex-direction:column;line-height:16px">
<span style="font-size:11.5px;color:var(--color-muted, oklch(0.708 0 0))">Linux, x86_64 or aarch64</span>
<span style="display:none">: </span>
<span style="font-size:13px;color:var(--color-fg, oklch(0.97 0 0))">glibc ≥ 2.35</span>
</span></li>
<li style="display:flex;align-items:center;gap:7px;min-height:32px;box-sizing:border-box;margin:0;padding:5px 8px;border:1px solid var(--color-border-strong, oklch(0.371 0 0));border-radius:4px;background:var(--color-code-bg, oklch(0.145 0 0));color:var(--color-fg, oklch(0.97 0 0));text-decoration:none">
<svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="currentColor" style="display:block;flex:none;color:var(--color-muted, oklch(0.708 0 0))">
<path d="M8.948 8.798v-1.43a6.7 6.7 0 0 1 .424-.018c3.922-.124 6.493 3.374 6.493 3.374s-2.774 3.851-5.75 3.851c-.398 0-.787-.062-1.158-.185v-4.346c1.528.185 1.837.857 2.747 2.385l2.04-1.714s-1.492-1.952-4-1.952a6.016 6.016 0 0 0-.796.035m0-4.735v2.138l.424-.027c5.45-.185 9.01 4.47 9.01 4.47s-4.08 4.964-8.33 4.964c-.37 0-.733-.035-1.095-.097v1.325c.3.035.61.062.91.062 3.957 0 6.82-2.023 9.593-4.408.459.371 2.34 1.263 2.73 1.652-2.633 2.208-8.772 3.984-12.253 3.984-.335 0-.653-.018-.971-.053v1.864H24V4.063zm0 10.326v1.131c-3.657-.654-4.673-4.46-4.673-4.46s1.758-1.944 4.673-2.262v1.237H8.94c-1.528-.186-2.73 1.245-2.73 1.245s.68 2.412 2.739 3.11M2.456 10.9s2.164-3.197 6.5-3.533V6.201C4.153 6.59 0 10.653 0 10.653s2.35 6.802 8.948 7.42v-1.237c-4.84-.6-6.492-5.936-6.492-5.936z"/>
</svg>
<span style="display:flex;flex-direction:column;line-height:16px">
<span style="font-size:11.5px;color:var(--color-muted, oklch(0.708 0 0))">NVIDIA GPU</span>
<span style="display:none">: </span>
<span style="font-size:13px;color:var(--color-fg, oklch(0.97 0 0))">CUDA 13 driver, steps 2 and 5</span>
</span></li>
<li style="display:flex;align-items:center;gap:7px;min-height:32px;box-sizing:border-box;margin:0;padding:5px 8px;border:1px solid var(--color-border-strong, oklch(0.371 0 0));border-radius:4px;background:var(--color-code-bg, oklch(0.145 0 0));color:var(--color-fg, oklch(0.97 0 0));text-decoration:none">
<svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="currentColor" style="display:block;flex:none;color:var(--color-muted, oklch(0.708 0 0))">
<path d="M3 15.731c1.968 1.507 5.234 2.269 9 2.269c3.76 0 7.025 -.76 9 -2.252v2.252c0 2.425 -3.895 3.936 -8.693 3.998l-.307 .002c-4.938 0 -9 -1.523 -9 -4z"/>
<path d="M3 9.731c1.968 1.507 5.234 2.269 9 2.269c3.76 0 7.025 -.76 9 -2.252v2.252c0 2.477 -4.062 4 -9 4c-4.798 0 -8.77 -1.438 -8.979 -3.795l-.016 -.101l-.005 -.104z"/>
<path d="M12 2c1.041 0 2.044 .068 2.977 .198l.469 .071q .84 .14 1.586 .348l.44 .131l.075 .024a11 11 0 0 1 .805 .3l.199 .086q .535 .242 .967 .53q .165 .11 .313 .225a3.8 3.8 0 0 1 .669 .668l.091 .128q .07 .105 .129 .211l.07 .139q .163 .35 .2 .73l.01 .211c0 2.477 -4.062 4 -9 4c-4.798 0 -8.77 -1.438 -8.979 -3.795a1 1 0 0 1 -.021 -.205l.005 -.104l.016 -.1c.205 -2.306 4.01 -3.733 8.667 -3.794z"/>
</svg>
<span style="display:flex;flex-direction:column;line-height:16px">
<span style="font-size:11.5px;color:var(--color-muted, oklch(0.708 0 0))">Disk</span>
<span style="display:none">: </span>
<span style="font-size:13px;color:var(--color-fg, oklch(0.97 0 0))">~6 GiB (step 1) to ~20 GiB (step 6)</span>
</span></li>
<li style="margin:0;padding:0">
<a href="https://github.com/rerun-io/examples-monorepo" style="display:flex;align-items:center;gap:7px;min-height:32px;box-sizing:border-box;margin:0;padding:5px 8px;border:1px solid var(--color-border-strong, oklch(0.371 0 0));border-radius:4px;background:var(--color-code-bg, oklch(0.145 0 0));color:var(--color-fg, oklch(0.97 0 0));text-decoration:none">
<svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="currentColor" style="display:block;flex:none;color:var(--color-muted, oklch(0.708 0 0))">
<path d="M5.315 2.1c.791 -.113 1.9 .145 3.333 .966l.272 .161l.16 .1l.397 -.083a13.3 13.3 0 0 1 4.59 -.08l.456 .08l.396 .083l.161 -.1c1.385 -.84 2.487 -1.17 3.322 -1.148l.164 .008l.147 .017l.076 .014l.05 .011l.144 .047a1 1 0 0 1 .53 .514a5.2 5.2 0 0 1 .397 2.91l-.047 .267l-.046 .196l.123 .163c.574 .795 .93 1.728 1.03 2.707l.023 .295l.007 .272c0 3.855 -1.659 5.883 -4.644 6.68l-.245 .061l-.132 .029l.014 .161l.008 .157l.004 .365l-.002 .213l-.003 3.834a1 1 0 0 1 -.883 .993l-.117 .007h-6a1 1 0 0 1 -.993 -.883l-.007 -.117v-.734c-1.818 .26 -3.03 -.424 -4.11 -1.878l-.535 -.766c-.28 -.396 -.455 -.579 -.589 -.644l-.048 -.019a1 1 0 0 1 .564 -1.918c.642 .188 1.074 .568 1.57 1.239l.538 .769c.76 1.079 1.36 1.459 2.609 1.191l.001 -.678l-.018 -.168a5.03 5.03 0 0 1 -.021 -.824l.017 -.185l.019 -.12l-.108 -.024c-2.976 -.71 -4.703 -2.573 -4.875 -6.139l-.01 -.31l-.004 -.292a5.6 5.6 0 0 1 .908 -3.051l.152 -.222l.122 -.163l-.045 -.196a5.2 5.2 0 0 1 .145 -2.642l.1 -.282l.106 -.253a1 1 0 0 1 .529 -.514l.144 -.047l.154 -.03z"/>
</svg>
<span style="display:flex;flex-direction:column;line-height:16px">
<span style="font-size:11.5px;color:var(--color-muted, oklch(0.708 0 0))">GitHub, examples-monorepo</span>
<span style="display:none">: </span>
<span style="font-size:13px;color:var(--color-fg, oklch(0.97 0 0));text-decoration:underline;text-decoration-color:var(--color-border-strong, oklch(0.371 0 0));text-underline-offset:3px">main</span>
</span>
</a></li>
</ul>

### With a coding agent

Paste a prompt into any coding agent or into the Rerun viewer's agent panel.
The agent asks before it installs anything.

Step 1 — ingest and register one GSI RoboCap-10k episode (no GPU):

```agent-prompt
Install and run the Rerun RoboCap ingest example on this machine: it downloads one episode of GSI's public RoboCap-10k release, converts it into Rerun recordings and registers them in a Rerun DB Local instance. Do the steps in order and stop at the first that fails.

1. Check the machine. This example needs Linux (x86_64 or aarch64). Run `uname -sm` and `ldd --version`. If it is not Linux or glibc is older than 2.35, stop and tell me why.
2. Check Pixi with `pixi --version`; it must be 0.83 or newer. Use Pixi for everything; do not use pip, uv or conda.
3. Choose where the code goes. Propose `~/rerun-examples/examples-monorepo` (not /tmp: the environment and the data need about 6 GiB and must survive a reboot). Run `df -h` on its nearest existing parent (e.g. `df -h ~`), because the folder does not exist yet. Then ask me ONE question that covers everything: the folder, the free space there, and, if needed, that you will install Pixi (`curl -fsSL https://pixi.sh/install.sh | sh`) or update it (`pixi self-update`). Wait for my answer, and use another folder if I name one. If less than 6 GiB is free there, say so in the question.
4. Get the code. If the folder already holds a clone of https://github.com/rerun-io/examples-monorepo, run `git pull` in it; otherwise `git clone --depth 1 https://github.com/rerun-io/examples-monorepo.git <folder>`. Then `cd <folder>`. If you installed Pixi, open a new shell (or source the shell rc) so `pixi` is on PATH.
5. Start Rerun DB Local. It listens on port 51235. Check the port first with `ss -ltnp | grep ':51235 '`. If it is free, start `pixi run --frozen -e dataforge dataforge-serve` in the background (it must keep running) and wait until the port listens. If something else listens there, start `pixi run --frozen -e dataforge rerun server --port <a free port>` in the background instead, and pass `--catalog-url rerun+http://127.0.0.1:<that port>` right after `dataforge-register` in step 6. Registrations live in Rerun DB Local's memory: if it stops, run the `dataforge-register` command of step 6 again.
6. Get, convert and register the episode (from the repo root):
   `pixi run --frozen -e dataforge dataforge-download gsi-robocap --root data/raw/gsi-robocap --sequences ep_e0fed0305fafd7b8da0fff40`
   `pixi run --frozen -e dataforge dataforge-convert gsi-robocap --root data/raw/gsi-robocap --sequences ep_e0fed0305fafd7b8da0fff40`
   `pixi run --frozen -e dataforge dataforge-register gsi-robocap --root data/raw/gsi-robocap`
   The last line must say `registered 1 base, 1 pose, 1 projections, 1 actions rrds into 'gsi-robocap'`. Flags of `dataforge-register` itself, such as `--catalog-url`, go before `gsi-robocap`.
7. Show the result. With a display, run `pixi run --frozen -e dataforge rerun rerun+http://127.0.0.1:51235` (or the URL from step 5): it opens the viewer on Rerun DB Local; open the `gsi-robocap` dataset and its segment `gsi-robocap__ep_e0fed0305fafd7b8da0fff40`. Inside the Rerun viewer's agent panel, or with no display, tell me to open that URL in a Rerun viewer that can reach this machine.
8. When it finishes, tell me what ran, how long each step took, the folder and its size on disk (`du -sh <folder>`), that Rerun DB Local keeps running until I stop it, that deleting the folder removes the code, the data and the environment (the downloaded packages stay in Pixi's cache), and that more episodes go in the same way, with more `--sequences`.
```

<details>
<summary>Show prompt</summary>
<pre style="white-space:pre-wrap"><code>Install and run the Rerun RoboCap ingest example on this machine: it downloads one episode of GSI&#x27;s public RoboCap-10k release, converts it into Rerun recordings and registers them in a Rerun DB Local instance. Do the steps in order and stop at the first that fails.
&nbsp;
1. Check the machine. This example needs Linux (x86_64 or aarch64). Run `uname -sm` and `ldd --version`. If it is not Linux or glibc is older than 2.35, stop and tell me why.
2. Check Pixi with `pixi --version`; it must be 0.83 or newer. Use Pixi for everything; do not use pip, uv or conda.
3. Choose where the code goes. Propose `~/rerun-examples/examples-monorepo` (not /tmp: the environment and the data need about 6 GiB and must survive a reboot). Run `df -h` on its nearest existing parent (e.g. `df -h ~`), because the folder does not exist yet. Then ask me ONE question that covers everything: the folder, the free space there, and, if needed, that you will install Pixi (`curl -fsSL https://pixi.sh/install.sh | sh`) or update it (`pixi self-update`). Wait for my answer, and use another folder if I name one. If less than 6 GiB is free there, say so in the question.
4. Get the code. If the folder already holds a clone of https://github.com/rerun-io/examples-monorepo, run `git pull` in it; otherwise `git clone --depth 1 https://github.com/rerun-io/examples-monorepo.git &lt;folder&gt;`. Then `cd &lt;folder&gt;`. If you installed Pixi, open a new shell (or source the shell rc) so `pixi` is on PATH.
5. Start Rerun DB Local. It listens on port 51235. Check the port first with `ss -ltnp | grep &#x27;:51235 &#x27;`. If it is free, start `pixi run --frozen -e dataforge dataforge-serve` in the background (it must keep running) and wait until the port listens. If something else listens there, start `pixi run --frozen -e dataforge rerun server --port &lt;a free port&gt;` in the background instead, and pass `--catalog-url rerun+http://127.0.0.1:&lt;that port&gt;` right after `dataforge-register` in step 6. Registrations live in Rerun DB Local&#x27;s memory: if it stops, run the `dataforge-register` command of step 6 again.
6. Get, convert and register the episode (from the repo root):
   `pixi run --frozen -e dataforge dataforge-download gsi-robocap --root data/raw/gsi-robocap --sequences ep_e0fed0305fafd7b8da0fff40`
   `pixi run --frozen -e dataforge dataforge-convert gsi-robocap --root data/raw/gsi-robocap --sequences ep_e0fed0305fafd7b8da0fff40`
   `pixi run --frozen -e dataforge dataforge-register gsi-robocap --root data/raw/gsi-robocap`
   The last line must say `registered 1 base, 1 pose, 1 projections, 1 actions rrds into &#x27;gsi-robocap&#x27;`. Flags of `dataforge-register` itself, such as `--catalog-url`, go before `gsi-robocap`.
7. Show the result. With a display, run `pixi run --frozen -e dataforge rerun rerun+http://127.0.0.1:51235` (or the URL from step 5): it opens the viewer on Rerun DB Local; open the `gsi-robocap` dataset and its segment `gsi-robocap__ep_e0fed0305fafd7b8da0fff40`. Inside the Rerun viewer&#x27;s agent panel, or with no display, tell me to open that URL in a Rerun viewer that can reach this machine.
8. When it finishes, tell me what ran, how long each step took, the folder and its size on disk (`du -sh &lt;folder&gt;`), that Rerun DB Local keeps running until I stop it, that deleting the folder removes the code, the data and the environment (the downloaded packages stay in Pixi&#x27;s cache), and that more episodes go in the same way, with more `--sequences`.</code></pre>
</details>

Step 2 — add the head-pose layer on two RoboCap sample sessions (NVIDIA GPU):

```agent-prompt
Install and run the Rerun RoboCap head-pose example on this machine: it converts a public RoboCap head-camera session into Rerun recordings, registers them in a Rerun DB Local instance, and adds a head-pose layer computed by slam-rs. Do the steps in order and stop at the first that fails.

1. Check the machine. This example needs Linux (x86_64 or aarch64) with an NVIDIA GPU and a driver for CUDA 13 or newer. Run `uname -sm`, `nvidia-smi` and `ldd --version`. If it is not Linux, `nvidia-smi` is missing, the "CUDA Version" it prints is below 13.0, or glibc is older than 2.35, stop and tell me why.
2. Check Pixi with `pixi --version`; it must be 0.83 or newer. Use Pixi for everything; do not use pip, uv or conda.
3. Choose where the code goes. Propose `~/rerun-examples/examples-monorepo` (not /tmp: the environments, the data and the build need about 12 GiB and must survive a reboot). Run `df -h` on its nearest existing parent (e.g. `df -h ~`), because the folder does not exist yet. Then ask me ONE question that covers everything: the folder, the free space there, and, if needed, that you will install Pixi (`curl -fsSL https://pixi.sh/install.sh | sh`) or update it (`pixi self-update`). Wait for my answer, and use another folder if I name one. If less than 12 GiB is free there, say so in the question.
4. Get the code. If the folder already holds a clone of https://github.com/rerun-io/examples-monorepo, run `git pull` in it; otherwise `git clone --depth 1 https://github.com/rerun-io/examples-monorepo.git <folder>`. Then `cd <folder>`. If you installed Pixi, open a new shell (or source the shell rc) so `pixi` is on PATH.
5. Start Rerun DB Local. It listens on port 51235. Check the port first with `ss -ltnp | grep ':51235 '`. If it is free, start `pixi run --frozen -e dataforge dataforge-serve` in the background (it must keep running) and wait until the port listens. If something else listens there, start `pixi run --frozen -e dataforge rerun server --port <a free port>` in the background instead, and use `rerun+http://127.0.0.1:<that port>` as the Rerun DB Local URL below (`--catalog-url <url>` right after `dataforge-register`, `--catalog <url>` for `slam-rs-catalog-layer`). Registrations live in Rerun DB Local's memory: if it stops, run step 6 again, then step 7.
6. Get, convert and register the sessions (from the repo root):
   `pixi run --frozen -e dataforge hf download pablovela5620/robocap-example --repo-type dataset --local-dir packages/dataforge/data/raw/robocap`
   `pixi run --frozen -e dataforge dataforge-convert robocap --root data/raw/robocap`
   `pixi run --frozen -e dataforge dataforge-register robocap --root data/raw/robocap`
   The last line must say `registered 2 base rrds into 'robocap'`. Flags of `dataforge-register` itself, such as `--catalog-url`, go before `robocap`.
7. Add the head-pose layer: `pixi run --frozen -e slam-rs-cuda slam-rs-catalog-layer --segment robocap__f408193e6447b3b0__s00000014 --output-dir $PWD/packages/dataforge/data/dataforge/rrd/slam_rs`. The first run builds the Rust core, which takes a few minutes. It must print `Registered <N> poses`.
8. Show the result. With a display, run `pixi run --frozen -e dataforge rerun rerun+http://127.0.0.1:51235` (or the URL from step 5): it opens the viewer on Rerun DB Local; open the `robocap` dataset and its segment `robocap__f408193e6447b3b0__s00000014`. Inside the Rerun viewer's agent panel, or with no display, tell me to open that URL in a Rerun viewer that can reach this machine.
9. When it finishes, tell me what ran, how long each step took, the folder and its size on disk (`du -sh <folder>`), that Rerun DB Local keeps running until I stop it, and that deleting the folder removes the code, the data and the environments (the downloaded packages stay in Pixi's cache).
```

<details>
<summary>Show prompt</summary>
<pre style="white-space:pre-wrap"><code>Install and run the Rerun RoboCap head-pose example on this machine: it converts a public RoboCap head-camera session into Rerun recordings, registers them in a Rerun DB Local instance, and adds a head-pose layer computed by slam-rs. Do the steps in order and stop at the first that fails.
&nbsp;
1. Check the machine. This example needs Linux (x86_64 or aarch64) with an NVIDIA GPU and a driver for CUDA 13 or newer. Run `uname -sm`, `nvidia-smi` and `ldd --version`. If it is not Linux, `nvidia-smi` is missing, the &quot;CUDA Version&quot; it prints is below 13.0, or glibc is older than 2.35, stop and tell me why.
2. Check Pixi with `pixi --version`; it must be 0.83 or newer. Use Pixi for everything; do not use pip, uv or conda.
3. Choose where the code goes. Propose `~/rerun-examples/examples-monorepo` (not /tmp: the environments, the data and the build need about 12 GiB and must survive a reboot). Run `df -h` on its nearest existing parent (e.g. `df -h ~`), because the folder does not exist yet. Then ask me ONE question that covers everything: the folder, the free space there, and, if needed, that you will install Pixi (`curl -fsSL https://pixi.sh/install.sh | sh`) or update it (`pixi self-update`). Wait for my answer, and use another folder if I name one. If less than 12 GiB is free there, say so in the question.
4. Get the code. If the folder already holds a clone of https://github.com/rerun-io/examples-monorepo, run `git pull` in it; otherwise `git clone --depth 1 https://github.com/rerun-io/examples-monorepo.git &lt;folder&gt;`. Then `cd &lt;folder&gt;`. If you installed Pixi, open a new shell (or source the shell rc) so `pixi` is on PATH.
5. Start Rerun DB Local. It listens on port 51235. Check the port first with `ss -ltnp | grep &#x27;:51235 &#x27;`. If it is free, start `pixi run --frozen -e dataforge dataforge-serve` in the background (it must keep running) and wait until the port listens. If something else listens there, start `pixi run --frozen -e dataforge rerun server --port &lt;a free port&gt;` in the background instead, and use `rerun+http://127.0.0.1:&lt;that port&gt;` as the Rerun DB Local URL below (`--catalog-url &lt;url&gt;` right after `dataforge-register`, `--catalog &lt;url&gt;` for `slam-rs-catalog-layer`). Registrations live in Rerun DB Local&#x27;s memory: if it stops, run step 6 again, then step 7.
6. Get, convert and register the sessions (from the repo root):
   `pixi run --frozen -e dataforge hf download pablovela5620/robocap-example --repo-type dataset --local-dir packages/dataforge/data/raw/robocap`
   `pixi run --frozen -e dataforge dataforge-convert robocap --root data/raw/robocap`
   `pixi run --frozen -e dataforge dataforge-register robocap --root data/raw/robocap`
   The last line must say `registered 2 base rrds into &#x27;robocap&#x27;`. Flags of `dataforge-register` itself, such as `--catalog-url`, go before `robocap`.
7. Add the head-pose layer: `pixi run --frozen -e slam-rs-cuda slam-rs-catalog-layer --segment robocap__f408193e6447b3b0__s00000014 --output-dir $PWD/packages/dataforge/data/dataforge/rrd/slam_rs`. The first run builds the Rust core, which takes a few minutes. It must print `Registered &lt;N&gt; poses`.
8. Show the result. With a display, run `pixi run --frozen -e dataforge rerun rerun+http://127.0.0.1:51235` (or the URL from step 5): it opens the viewer on Rerun DB Local; open the `robocap` dataset and its segment `robocap__f408193e6447b3b0__s00000014`. Inside the Rerun viewer&#x27;s agent panel, or with no display, tell me to open that URL in a Rerun viewer that can reach this machine.
9. When it finishes, tell me what ran, how long each step took, the folder and its size on disk (`du -sh &lt;folder&gt;`), that Rerun DB Local keeps running until I stop it, and that deleting the folder removes the code, the data and the environments (the downloaded packages stay in Pixi&#x27;s cache).</code></pre>
</details>

Step 6 — replay a 5 s RoboCap sample clip through the cap's SLAM and hand tracking:

```agent-prompt
Install and run the Rerun RoboCap live example on this machine: it replays a 5 s public clip from a RoboCap head-worn rig through the rig's own SLAM and hand-tracking code, saves the result as a Rerun recording and opens it. Do the steps in order and stop at the first that fails.

1. Check the machine. This example needs Linux (x86_64 or aarch64). Run `uname -sm` and `ldd --version`, and `nvidia-smi` if it exists. If it is not Linux or glibc is older than 2.35, stop and tell me why. Without an NVIDIA GPU it may still run, but say that this was not tested.
2. Check Pixi with `pixi --version`; it must be 0.83 or newer. Use Pixi for everything; do not use pip, uv or conda.
3. Choose where the code goes. Propose `~/rerun-examples/examples-monorepo` (not /tmp: the environments, the data and the build need about 20 GiB and must survive a reboot). Run `df -h` on its nearest existing parent (e.g. `df -h ~`), because the folder does not exist yet. Then ask me ONE question that covers everything: the folder, the free space there, and, if needed, that you will install Pixi (`curl -fsSL https://pixi.sh/install.sh | sh`) or update it (`pixi self-update`). Wait for my answer, and use another folder if I name one. If less than 20 GiB is free there, say so in the question.
4. Get the code. If the folder already holds a clone of https://github.com/rerun-io/examples-monorepo, run `git pull` in it; otherwise `git clone --depth 1 https://github.com/rerun-io/examples-monorepo.git <folder>`. Then `cd <folder>`. If you installed Pixi, open a new shell (or source the shell rc) so `pixi` is on PATH.
5. Run `pixi run --frozen -e robocap-live robocap-live-demo` from the repo root. It downloads the clip and the hand models, builds `robocap-live` (Rust, a few minutes the first time), replays the clip, saves `packages/robocap-live/data/robocap-live-demo.rrd` and opens it in the Rerun viewer. It must print a JSON summary line with `"framesets":150`. Inside the Rerun viewer's agent panel, or with no display, opening the viewer at the end fails after the file is saved: then tell me to open `packages/robocap-live/data/robocap-live-demo.rrd` in a Rerun viewer.
6. When it finishes, tell me what ran, how long it took, the `slam_ok` and `hands_errors` counts and the `p50` of `slam` and `hands` from the summary, the folder and its size on disk (`du -sh <folder>`), and that deleting the folder removes the code, the data and the environments (the downloaded packages stay in Pixi's cache).
```

<details>
<summary>Show prompt</summary>
<pre style="white-space:pre-wrap"><code>Install and run the Rerun RoboCap live example on this machine: it replays a 5 s public clip from a RoboCap head-worn rig through the rig&#x27;s own SLAM and hand-tracking code, saves the result as a Rerun recording and opens it. Do the steps in order and stop at the first that fails.
&nbsp;
1. Check the machine. This example needs Linux (x86_64 or aarch64). Run `uname -sm` and `ldd --version`, and `nvidia-smi` if it exists. If it is not Linux or glibc is older than 2.35, stop and tell me why. Without an NVIDIA GPU it may still run, but say that this was not tested.
2. Check Pixi with `pixi --version`; it must be 0.83 or newer. Use Pixi for everything; do not use pip, uv or conda.
3. Choose where the code goes. Propose `~/rerun-examples/examples-monorepo` (not /tmp: the environments, the data and the build need about 20 GiB and must survive a reboot). Run `df -h` on its nearest existing parent (e.g. `df -h ~`), because the folder does not exist yet. Then ask me ONE question that covers everything: the folder, the free space there, and, if needed, that you will install Pixi (`curl -fsSL https://pixi.sh/install.sh | sh`) or update it (`pixi self-update`). Wait for my answer, and use another folder if I name one. If less than 20 GiB is free there, say so in the question.
4. Get the code. If the folder already holds a clone of https://github.com/rerun-io/examples-monorepo, run `git pull` in it; otherwise `git clone --depth 1 https://github.com/rerun-io/examples-monorepo.git &lt;folder&gt;`. Then `cd &lt;folder&gt;`. If you installed Pixi, open a new shell (or source the shell rc) so `pixi` is on PATH.
5. Run `pixi run --frozen -e robocap-live robocap-live-demo` from the repo root. It downloads the clip and the hand models, builds `robocap-live` (Rust, a few minutes the first time), replays the clip, saves `packages/robocap-live/data/robocap-live-demo.rrd` and opens it in the Rerun viewer. It must print a JSON summary line with `&quot;framesets&quot;:150`. Inside the Rerun viewer&#x27;s agent panel, or with no display, opening the viewer at the end fails after the file is saved: then tell me to open `packages/robocap-live/data/robocap-live-demo.rrd` in a Rerun viewer.
6. When it finishes, tell me what ran, how long it took, the `slam_ok` and `hands_errors` counts and the `p50` of `slam` and `hands` from the summary, the folder and its size on disk (`du -sh &lt;folder&gt;`), and that deleting the folder removes the code, the data and the environments (the downloaded packages stay in Pixi&#x27;s cache).</code></pre>
</details>

### By hand

Each package's README lists its commands: [dataforge](https://github.com/rerun-io/examples-monorepo/tree/main/packages/dataforge) (steps 1 and 2), [slam-rs](https://github.com/rerun-io/examples-monorepo/tree/main/packages/slam-rs) (step 2), and [robocap-live](https://github.com/rerun-io/examples-monorepo/tree/main/packages/robocap-live) (steps 5 and 6).

### Run times

Each public part on one PC (with an NVIDIA RTX 5090 for GPU steps):

| Part | Output | Time |
|---|---|---|
| Download, convert, register | one GSI RoboCap-10k episode, 0.13 GiB, as one segment | 14 s, no re-encode |
| Head-pose layer | 987 poses for the 995 framesets of a sample session | 7.6 s (first run builds the Rust core, about 4 min) |
| Hands layer | the cap's hand pipeline on 1,003 framesets | 26 s |
| Replay on the PC | 150 framesets of the sample clip | 1.3 s |

## Papers and credits

* [RoboCap-10k](https://www.gsi.company/blogs/robocap-10k) (GSI, 2026): the rig and GSI's public RoboCap dataset: training data and the held-out scenes of steps 3 to 5.
* [Kalibr](https://github.com/ethz-asl/kalibr), Furgale et al. (ETH Zürich): the factory camera and IMU calibration.
* [Basalt: Visual-Inertial Mapping with Non-Linear Factor Recovery](https://arxiv.org/abs/1904.06504), Usenko et al. (TUM, 2019): the baseline slam-rs is measured against, and the source of the fixed camera-to-IMU offset.
* [UmeTrack: Unified multi-view end-to-end hand tracking for VR](https://arxiv.org/abs/2211.00099), Han et al. (Meta, 2022): training data, and the hand model and skeleton of `robocap-live`.
* [SHOW3D](https://arxiv.org/abs/2603.28760), Rim et al. (Meta, 2026), and [Gen-HumanEgo](https://huggingface.co/datasets/genrobot2025/Gen-HumanEgo): training data and held-out sets.
* [HOT3D](https://arxiv.org/abs/2411.19167), Banerjee et al. (Meta, 2024): a held-out set, never trained on.
* [HO-Cap](https://irvlutd.github.io/HOCap/) (UT Dallas): a held-out set, never trained on.
* Icons: [Tabler Icons](https://tabler.io/icons) (MIT).
* Data: the pictures and the video show GSI's public RoboCap-10k release.
  The parts of steps 2, 5 and 6 that run on public data use RoboCap sample sessions recorded by Rerun: [pablovela5620/robocap-example](https://huggingface.co/datasets/pablovela5620/robocap-example) and [pablovela5620/robocap-live-sample](https://huggingface.co/datasets/pablovela5620/robocap-live-sample).
