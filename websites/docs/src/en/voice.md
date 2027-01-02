---
title: "Voice mode"
description: "Talk to it, and have it answer out loud."
section: use
---

**Talk** in the Chat sidebar is a spoken conversation, not dictation. It listens continuously, works out when you have finished, answers out loud, and lets you cut in.

Use a headset, so the microphone does not pick up its own voice.

![Draggy's voice mode, waiting to start listening.](shot:app-talk)

## Keys

| Key | Action |
| --- | --- |
| `Esc` | End the conversation |
| `Space` | Mute or unmute the microphone. With **Push to talk**, hold it while you speak |

Use the buttons on the Talk screen to skip the reply or show the transcript.

## Voices

**Basic** uses the voices your operating system provides. **Natural** is a neural voice that runs on your computer. It is downloaded from Hugging Face the first time, and speaks English, French, Spanish and Russian. Speed has four steps: 0.9x, 1x, 1.1x and 1.25x.

In English, **Natural** uses a voice pack of about 630 MB. Talk asks before it downloads it, and checks every file. You get seven voices and can change voice while you talk. The microphone is hands-free unless you pick **Push to talk**, on the Talk screen or in Talk settings.

**Cloud** sends the reply text, and not your speech, to OpenAI or Google Gemini, so that provider's voice can speak it. You agree to each provider first. If a cloud voice fails mid-reply, a local voice finishes it. In Talk settings you pick the cloud voice model and voice name.

Listening runs on your machine. In English, the voice pack listens with Cohere Transcribe Nano, and the other voices use Moonshine base. Other languages use Whisper base. Your audio is not uploaded.

## Read aloud

Every reply has a **Read aloud** button and a **Save as audio** button. On the Created files page, the preview of a Markdown, text or Word file has them too. Code blocks are not read out.

**Read aloud** uses the **Natural** voice if you picked it, and your operating system's voice otherwise, including when Talk is set to **Cloud**.

**Save as audio** writes a WAV file with the Natural voice, so it is there when the app is in English, French, Spanish or Russian. A recording can be about 19 minutes long. The first use of the Natural voice here downloads it from Hugging Face. In English that is a separate download from the voice pack Talk uses.

## When it goes wrong

- **It interrupts itself.** Its own voice is reaching the microphone. Use headphones. In English, Draggy notices this and finishes its reply. If it happens again, you can no longer talk over it until you open Talk again.
- **It is slow.** The Talk screen shows the reply time in milliseconds. If it stays high, try a smaller talk model.
- **"Basic detection".** The neural speech detector did not load, so a simpler one is in use.
