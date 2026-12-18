<!--[metadata]
title = "Training the ABC-DiT policy with the Rerun dataloader"
steps = ["train"]
description = "Compare ABC-DiT training speed and policy quality when streaming from Cloudflare R2 or reading from a local cache."
tags = ["Robotics", "Imitation learning", "Rerun DB", "Video", "YUV", "Loader"]
thumbnail = "https://static.rerun.io/ab4fb46718e28be07c6b93514d763b41610085a9_abc-dit-training-loss-thumbnail.png"
thumbnail_dimensions = [768, 576]
-->

We used the [Rerun dataloader](https://rerun.com/docs/train/dataloader) to fine-tune the [ABC-DiT XL](https://arxiv.org/abs/2606.27375) robot policy on demonstrations of pouring beads into a container.
The dataloader streamed camera images, robot states, and actions from Cloudflare R2 through [Rerun DB](https://rerun.com/hub), so each training machine could start without downloading the full dataset.
We compared streaming with ABC’s local cache loader by measuring how fast the model trained and how often the trained policies completed the pour in [ABC-Sim](https://github.com/amazon-far/abc/blob/main/abc_sim/README.md).

On the same two H100 GPUs, streaming reached **98.3% of the local-cache training rate**.
The GPUs ran on [Modal](https://modal.com/) in AWS US-East, with the recordings in Western North America.

<div><video src="https://static.rerun.io/7ccd200235f03a8f5f9633c8a63cca3b30fb23c8_abc-dit-pouring-demonstration-full.mp4" width="100%" controls muted playsinline preload="metadata" poster="https://static.rerun.io/f87368bf6de875da1c8a4d926071e77467a59d6a_abc-dit-pouring-demonstration-full-poster.jpg" aria-label="ABC-Sim pouring demonstration with three camera views and synchronized joint plots"></video></div>

*The overhead and two wrist cameras show the pour.
Below them, the plots track the left arm’s measured and commanded joint positions.
[Explore the synchronized camera views and joint signals in Rerun](https://app.rerun.io/version/0.43.1/?url=https%3A%2F%2Fstatic.rerun.io%2Frrd%2F0.40.0%2Fpouring-source_414bbe2421b40cc78f4870a097935a59d55e6e7c.rrd).
[ABC-130k pouring demonstrations](https://huggingface.co/datasets/XDOF/ABC-130k/tree/main/data/sim/pouring_beads) · [Apache 2.0 license](https://www.apache.org/licenses/LICENSE-2.0).*

## From a recording to a training sample

ABC-DiT uses camera images, robot state, and a task instruction to predict the robot’s next movements.
For the baseline, the [ABC training pipeline](https://github.com/amazon-far/abc) read these demonstrations from episode files on local disk.
For the streaming runs, we registered the episode recordings in Rerun DB and used the Rerun dataloader to supply the same inputs to the trainer.

At frame 27, for example, a sample pairs the three camera views and current robot state with the 30 demonstrated actions at frames 27 through 56.
We added an optional training [layer](https://rerun.com/docs/manage/layers) with the cameras and robot signals aligned to a common frame index.
That let [`TimeAlignedSampling`](https://rerun.com/docs/train/dataloader) read the fields at the requested frames and start video decoding at the preceding keyframe.

![Frame 27 supplies the observation, frames 27 through 56 supply the actions, and video decoding starts at frame 20](https://static.rerun.io/ac107da30e8471355448a1f04e0a1a168ee9826b_sample-window.svg)

### Prepare the training layer

For each extracted ABC-Sim episode, the converter writes a training RRD with the same recording ID as its base layer.
It splits the stacked video into three H.264 streams with a keyframe every ten frames, and writes the state and action signals in blocks of 1,000 frames.
It places camera chunks for the same ten frames next to each other so the loader can fetch the three views together. [See the converter in `prepare_training_layer.py`](https://github.com/rerun-io/rerun/blob/main/examples/python/abc_dit_dataloader/prepare_training_layer.py)

To get the pouring episodes, run `uv run prepare.py --sim-data pour` in the ABC checkout.
From this example directory, set `EPISODE_DIR` to a pouring episode under ABC’s `cache/train_sim/` and run the converter with NumPy, PyAV with libx264, and the Rerun Python SDK installed.

```bash
python prepare_training_layer.py "$EPISODE_DIR" "training_rrds/$(basename "$EPISODE_DIR").rrd"
```

Repeat for any other training episodes, then run `rerun server -d abc_sim=training_rrds` to serve them locally for the fine-tuning example below.

### Read a training sample

Each camera field reads one frame and each action field requests 30 consecutive values.
The snippet shows the top camera and left-arm action fields from [`rerun_loader.py`](https://github.com/rerun-io/rerun/blob/main/examples/python/abc_dit_dataloader/rerun_loader.py).

```python
from rerun.experimental import dataloader as rdl

root = "/training_gop10_v1"
image = rdl.Field(
    f"{root}/top-camera:VideoStream:sample",
    decode=rdl.VideoFrameDecoder(codec="h264", output_format="yuv420p"),
)
action = rdl.Field(
    f"{root}/left/arm/action/q:Scalars:scalars",
    decode=rdl.NumericDecoder(),
    window=tuple(range(30)),
)
```

The full Rerun loader shuffles samples from the selected recordings and batches all three cameras, both arms, and both grippers.
The reference code prepares images on the CPU in one process.
The measured runs used multiple workers per GPU, a policy collator backed by `PooledBatchCollator(packed=True)`, and GPU image preprocessing.

### Fine-tuning ABC-DiT XL on pouring demonstrations

The three streaming runs started from ABC’s public multitask checkpoint, pretrained for 200,000 steps.
In the ABC checkout, `uv run prepare.py --pretrained` downloads the starting weights and their normalization statistics. [ABC checkpoint instructions](https://github.com/amazon-far/abc/blob/cd4ca33dc89c30fe2c836c4da7208cee3c9281cf/README.md#abc-dit-finetuning)

The `finetune_from_rerun` function loads ABC’s pretrained weights from its local `cache/` directory and fine-tunes the policy on batches streamed from the selected recordings. [See the training loop in `train.py`](https://github.com/rerun-io/rerun/blob/main/examples/python/abc_dit_dataloader/train.py)
Run the following from the example directory with the ABC checkout on your Python path.
Here `abc_sim` is a dataset of aligned pouring training episodes registered on your local Rerun server.
For a dataset containing multiple splits, pass your training episode IDs as `segments` when constructing `DataSource`.
The same code can connect to a Rerun DB dataset you have access to by changing the catalog URL.

```python
from pathlib import Path

import torch
from rerun.catalog import CatalogClient
from rerun.experimental.dataloader import DataSource
from train import finetune_from_rerun

client = CatalogClient("rerun+http://127.0.0.1:51234")
source = DataSource(client.get_dataset("abc_sim"))
policy = finetune_from_rerun(
    Path("/path/to/abc/cache/abc_dit_xl_200k_model.pt"),
    source,
    device=torch.device("cuda"),
)
```

The function constructs ABC’s `DiTPolicy(DiTConfig())`, loads the XL weights, and feeds it batches from `RerunIterableDataset`.
The adapter normalizes robot states and demonstrated actions with the checkpoint’s statistics.
During training, ABC-DiT sees a noisy action sequence alongside the three camera views, robot state, and CLIP-encoded instruction.
It learns to predict the difference between the sampled noise and the demonstrated actions.
During a rollout, it follows this learned flow in reverse to turn fresh noise into the robot’s next 30 actions. [ABC-DiT policy implementation](https://github.com/amazon-far/abc/blob/cd4ca33dc89c30fe2c836c4da7208cee3c9281cf/abc_minimal/dit.py#L932-L1006)

Each streamed batch drives one AdamW update in the [ABC-DiT training loop](https://github.com/amazon-far/abc/blob/cd4ca33dc89c30fe2c836c4da7208cee3c9281cf/abc_minimal/train_loop.py#L447-L468).

```python
for batch in batches:
    loss = policy(batch, max_action_prefix=8, prefix_conditioning_prob=1.0, prefix_noise_scale=0.0)
    loss.backward()
    torch.nn.utils.clip_grad_norm_(policy.parameters(), max_norm=10.0)
    optimizer.step()
    optimizer.zero_grad(set_to_none=True)
    scheduler.step()
```

To run a dataloader example with public data and the local Rerun server included in our open-source SDK, see the [LeRobot ACT example](https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader).

## How streaming compared with the local cache

We fine-tuned three policies with Rerun and one with the ABC cache loader, using the original split of 1,778 training episodes and 87 validation episodes.
Each run used the ABC-DiT XL training recipe for 25,000 updates with a global batch of 180.

### Both GPUs averaged about 95% utilization while streaming

For the throughput comparison, we ran the cache loader first and the streaming loader second on the same machine.
We timed steps 101–800, including model computation, preprocessing, device transfers, and batch waits.

| During training | Rerun streaming | ABC local cache |
| --- | ---: | ---: |
| Iterations/s | 2.566 | 2.612 |
| Global samples/s | **461.9** | **470.1** |
| Mean batch wait | 0.346 ms | 0.355 ms |
| Longest batch wait | 5.893 ms | 0.685 ms |
| GPU 0 utilization | 95.4% | 97.3% |
| GPU 1 utilization | 95.0% | 98.1% |

*Batch wait is the longer host-side wait across the two GPUs’ training processes at each step.
GPU work can continue during that wait.*

![Training throughput in 20-step intervals for both loaders](https://static.rerun.io/29752f7535377261fa0d23e2786f3cd4bc296392_measured-throughput-over-time.svg)

*Each point covers 20 training steps after warm-up.
The vertical axis starts at 2.0 iterations/s.*

During training, the rate also depends on how quickly the GPUs consume each batch.
In a separate ten-minute loader-only test on Modal in AWS US-West, CPU consumers drew **655.2 samples/s** with GPU work and device transfers excluded.

### Training loss followed the local-cache curve

Over the final 2,000 steps, mean logged loss was **0.02138 across the three Rerun runs** and **0.02184 for the cache run**.
The loaders sampled frames in different orders, and we could not independently verify the cache run’s exact starting checkpoint.

![Training loss on a logarithmic scale for the cache baseline and all three Rerun seeds through 25,000 steps](https://static.rerun.io/87e69e6a7be61825b1968c5b9604b12c268b5fe4_measured-training-loss.svg)

*The heavy lines show a 500-step trailing average on a logarithmic loss axis.*

### Held-out action error was similar across loaders

Every 5,000 steps we checked how closely each policy’s predicted actions matched the held-out demonstrations.
At the final checkpoint, normalized reconstruction error (MSE) ranged from **0.0479 to 0.0537 for Rerun**, compared with **0.0544 for the cache policy**.
Both evaluations used the same documented frame-selection rule, though the exact validation frames for the cache run were unavailable.

![Held-out action reconstruction error at each 5,000-step checkpoint](https://static.rerun.io/8e5535ea7774a527b3ba4edecb78fc23a8feb583_measured-validation-reconstruction.svg)

<details>
<summary>Held-out flow-matching loss</summary>
<p>At the final checkpoint the three Rerun runs ranged from 0.0737 to 0.0756, compared with 0.0753 for the cache run.</p>
<img src="https://static.rerun.io/8e0f0db2df00eb89e84f43dd6d626bfe7f8bffc1_measured-validation-loss.svg" alt="Held-out flow-matching loss for the four policies over training" />
</details>

### All four policies learned to pour, with success varying by seed

We gave each policy 200 attempts to pour the beads in simulation.
After each chunk of actions, the policy saw where the robot and beads had moved and predicted its next commands.

| Trained policy | Successful pours | Success rate |
| --- | ---: | ---: |
| Rerun, seed 123 | 158 / 200 | 79% |
| Rerun, seed 124 | 121 / 200 | 60.5% |
| Rerun, seed 125 | 157 / 200 | 78.5% |
| ABC local cache | 148 / 200 | 74% |

The Rerun policies averaged **72.7% success**, close to the cache policy’s **74%**.
The spread across the three Rerun runs was much larger than the gap between those averages.
One cache-trained policy gives us no estimate of how much its success rate varies across training seeds.
Each policy’s 200 attempts covered 101 distinct requested simulator seeds, and we evaluated Rerun seed 123 on an earlier runtime.

The two recordings show successful pours from separate evaluation sessions, played back in simulated time.

**Rerun-trained policy, seed 123**

<div><video src="https://static.rerun.io/3ed57305b3df5138fbbb8f382aac26681355e16f_abc-dit-rerun-rollout.mp4" width="100%" controls muted playsinline preload="metadata" poster="https://static.rerun.io/479fd896a9ce7ee0743383786e0ddc7c3d804ed2_abc-dit-rerun-rollout-poster.jpg" aria-label="Successful pour by the Rerun-trained policy, seed 123"></video></div>

**ABC local-cache policy**

<div><video src="https://static.rerun.io/0fca61532ce6bb238a102c55833517d2e50c8dd7_abc-dit-local-cache-rollout.mp4" width="100%" controls muted playsinline preload="metadata" poster="https://static.rerun.io/b2684affe72a10fb947e37fee39979b803adc4ec_abc-dit-local-cache-rollout-poster.jpg" aria-label="Successful pour by the ABC local-cache policy"></video></div>

## What the results show

Streaming the demonstrations from another region cost less than 2% of training throughput, and both GPUs stayed about 95% busy.
Training loss and held-out action error were similar for both loaders, and all four policies learned to pour.
Success rates varied more between Rerun seeds (60.5–79%) than between the loaders’ averages, so a sharper comparison of policy quality would need several cache-trained seeds.
For this task, every training machine can read from one shared copy of the dataset in Rerun DB without giving up speed or policy quality.
