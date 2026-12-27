---
title: "Local engines"
description: "The Draggy engine, colibri and the local servers Draggy can use."
section: providers
---

## On this computer

The Draggy engine comes first, with the models you downloaded in `Settings → Models`. Below it are the local servers Draggy knows: [colibri](doc:glossary#colibri), Ollama, LM Studio, llama.cpp server, vLLM, SGLang, Jan, LocalAI, KoboldCpp, text-generation-webui, GPT4All, llamafile and Lemonade.

> [!NOTE]
> The colibri engine is for large mixture-of-experts models that do not fit in memory. It reads parts of the model from the drive as it goes, so it is slow.

Start the server, then press **Scan**. Draggy asks the system which ports are open on this computer and lists the servers that answer with a model list. It leaves out ports that belong to databases, printers and other programs that aren't model servers. A server that wants an API key is listed too, and you enter the key when you add it. One Draggy cannot name shows as **OpenAI-compatible server**: add it only if you know which program it is. For a server on another machine, set its **Address** under **Advanced**. Some servers share a default port (colibri, vLLM and Lemonade on 8000; llama.cpp, LocalAI and llamafile on 8080), so a scan can list the wrong one.

## Local API

Draggy can also serve its own models to other programs. It is off by default, listens on `127.0.0.1:11500`, speaks the OpenAI, Anthropic and Ollama formats, needs a key, and answers two requests at a time by default. It is under `Settings → API`.
