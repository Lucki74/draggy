---
title: "Choosing a model"
description: "Which model fits your graphics card."
section: start
---

[Embedding models](doc:glossary#embedding-model) are listed as well. They turn text into vectors for the Library, and they cannot hold a conversation.

## Browsing and downloading

`Settings → Models` lists the top 100 trending GGUF models on Hugging Face, with search. Click a model to expand its quantization variants. Each shows its file size.

Click a variant's download button. Two downloads run at a time and the rest wait in a queue, so you can line up as many as you like. The download icon at the right of the search bar shows how many are on their way in a red badge. Click it to see each one with its progress, its time remaining and a cancel button. Cancelling a running download removes the partial `.download` file immediately, and cancelling a queued one just takes it out of the line.

Each installed model carries tags: **Chat**, **Code**, **Embedding** or **Images**. Embedding and image models are never offered as a chat model. A model the app cannot run yet, such as speech recognition or text to speech, is hidden from the download list.

## Loading into memory

Draggy loads a model only when you send a prompt. While the engine starts, the status line displays the load progress: copying the model into RAM or video memory, reading the model from disk, reading the prompt, and readying the engine.

![Draggy's Models settings with three downloads in progress: two running with time remaining and progress bars, one waiting in the queue, and a red badge showing 3 on the download icon.](shot:app-settings-downloads)

## Windows and Linux

Draggy picks the best model that fits in video memory and RAM together and still answers at a usable speed. It leaves a part of each free: 2 GB or more of the card on Windows, 1 GB or more on Linux, and at least 3.5 GB or a fifth of the RAM, whichever is more. The context and the part of the model that reads images count as well.

Weights that do not fit on the card are read from RAM, which is several times slower. A dense model reads all of them for every token. A mixture of experts (MoE) model reads only its active experts, so it can sit mostly in RAM. Draggy estimates the speed from where the weights end up and passes over a model it puts below 8 tokens per second.

These are the picks on Windows. Linux keeps less of the card free, so it sometimes gets the next size up. Under 2 GB of video memory counts as integrated graphics, which use RAM. With less than 8 GB of RAM and no card, the pick is LFM3 1.7B.

| Video memory | 8 GB RAM | 16 GB RAM | 32 GB RAM | 64 GB RAM |
| --- | --- | --- | --- | --- |
| None or integrated | Qwen 3.5 4B | Qwen 4 35B, Q1 | Qwen 4 35B | NemoChonk Nano 95B, Q3 |
| 8 GB | Qwen 3.5 9B | Qwen 4 35B, Q3 | Qwen 4 35B | NemoChonk Nano 95B |
| 12 GB | Qwen 4 35B, Q1 | Qwen 4 35B, IQ4 | Qwen 4 35B | NemoChonk Nano 95B |
| 16 GB | Qwen 4 35B, Q2 | Qwen 4 35B, IQ4 | Qwen 4 35B | NemoChonk Nano 95B |
| 24 GB | Muse Glimmer 1.5 30B | Muse Glimmer 1.5 30B | Muse Glimmer 1.5 30B | NemoChonk Nano 95B |

Q1 to Q5 is the quantization: a smaller number is a smaller file that follows the original model less closely. Without one, it is Q4. The download can be larger than the memory it needs: a third to a half of a Qwen 4 35B file is a lookup table that stays on the drive.

The setup shows the size of the download and also offers a lighter model, at most half as large. Both need 1.5 times their size free on the drive.

## Apple silicon

A Mac has no separate video memory. Draggy uses 67% of the unified memory up to 36 GB and 75% above that, counts it once, and leaves the rest to the system. A Pro, Max or Ultra chip has more memory bandwidth, so it can run a dense model that a base chip would answer slowly from.

| Unified memory | Base | Pro | Max or Ultra |
| --- | --- | --- | --- |
| From 8 GB | Qwen 3.5 4B | Qwen 3.5 4B | Qwen 3.5 4B |
| From 16 GB | Qwen 3.5 9B | Qwen 3.5 9B | Qwen 3.5 9B |
| From 24 GB | Qwen 4 35B, Q2 | Qwen 4 35B, Q2 | Qwen 4 35B, Q2 |
| From 32 GB | Qwen 4 35B, Q3 | Muse Glimmer 1.5 30B, Q3 | Muse Glimmer 1.5 30B |
| From 48 GB | Qwen 4 35B | Muse Glimmer 1.5 30B, Q3 | Muse Glimmer 1.5 30B, Q5 |
| From 64 GB | NemoChonk Nano 95B, IQ3 | Muse Glimmer 1.5 30B, Q3 | Muse Glimmer 1.5 30B, Q5 |
| From 96 GB | NemoChonk Nano 95B | NemoChonk Nano 95B | NemoChonk Nano 95B |
| From 256 GB | DeepSeek V4.1 Flash, Q2 | DeepSeek V4.1 Flash, Q2 | DeepSeek V4.1 Flash, Q2 |

On macOS, Draggy supports Apple silicon only. Macs with an Intel processor are not supported.

## Reading the GPU figure

`Settings → Models` shows how much of each model fits on the GPU, as a percentage. Green means 98% or more of the model fits. Amber, from 60% to 98%, runs with part of it on the CPU, which is slower. Red, below 60%, is a size too big: step down a size.

A loaded model gets an **Unload** button there, which frees the video memory without deleting anything.

The trash button deletes a model, even one a role is using. That role then falls back to a model that is left.

## The side model {#side-model}

**Side model**, in `Settings → Models`, runs summaries, titles and quick subagents on a second engine beside the main model. Draggy places it on the GPU or the CPU where it fits, and says when there is no room. **Off** leaves that work to the main model.

## The [talk](doc:glossary#talk) model

[Voice mode](doc:voice) answers with the chat model. To give it another one, pick it in `Settings → Chat → Talk`.
