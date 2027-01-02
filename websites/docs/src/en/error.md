---
title: "Error messages"
description: "The error messages Draggy can show, what each one means, and what to do next."
---

## Local engine {#engine}

### Draggy could not reach its model engine {#engine-unreachable}

The engine stopped or was blocked before it could answer.

#### What it means

Draggy started the engine and then could not connect to it. The engine has stopped, most often because it ran out of memory partway through, or something on the computer blocked the connection. The connection never leaves your machine.

#### What to do

- Send the message again. Draggy starts the engine again for you.
- If it keeps happening, the model is probably too large for the memory you have. See [not enough memory](doc:error#out-of-memory).
- Check that a firewall or antivirus program is not blocking connections between Draggy and `127.0.0.1`.

### The model engine could not be started {#engine-would-not-start}

Draggy could not launch the engine, and gave no further reason.

#### What it means

Draggy runs a small engine program to run models. Launching it failed and nothing said why. The usual cause is that the program is missing, or was quarantined or blocked by security software.

#### What to do

- Restart Draggy and try again.
- Look in your security software's quarantine for `llama-server`, and allow it.
- If the engine is gone, start a local model: Draggy downloads the engine from GitHub first. If that download fails, check that this computer can reach `github.com`, then start the model again.

### The model took too long to load {#load-timeout}

The engine did not become ready within the time Draggy allows.

#### What it means

Draggy waits for the engine to finish loading a model, longer for a bigger file: between 30 seconds and 3 minutes. If the model is not ready by then, Draggy gives up rather than leave you waiting.

The usual cause is a model that is close to, or over, the size of your memory, so the computer keeps swapping instead of loading. A slow disk, or antivirus scanning a freshly downloaded file, does the same.

#### What to do

- Try again. The second load can be quicker.
- Choose a smaller model, or close other heavy programs first.
- If it happens with every model, see [not enough memory](doc:error#out-of-memory).

### The engine stopped while loading the model {#engine-stopped-loading}

The engine exited during loading, and the words after the exit code say why.

#### What it means

The engine started and then quit before the model finished loading. The message ends with the exit code and the engine's own last words, and those are the part that says what went wrong.

#### What to do

- If the words mention memory, see [not enough memory](doc:error#out-of-memory).
- If they mention an unknown architecture, see [the engine does not support this model yet](doc:error#unsupported-architecture).
- If they mention the file, see [the model file is damaged](doc:error#damaged-model-file).
- Otherwise send the words to us with your log; the last section below says how.

### Another model was started first {#another-model-started}

Choosing a second model while the first was loading abandoned the first.

#### What it means

Draggy runs one model at a time. If you pick another model, or send a message with a different one selected, while the first is still loading, the first load is abandoned so the newer request can have the engine. This message is about the abandoned one.

#### What to do

- Nothing is broken. Wait for the model you chose last to finish loading.
- Send the message again once it has.

### Another program is using the engine's port {#port-in-use}

The engine listens on a local port that something else is holding.

#### What it means

Draggy talks to its engine on port `11435` of your own computer. Another program is holding that port, so the engine cannot start. It is often a second copy of Draggy, or an engine left running after a crash.

#### What to do

- Close any other copy of Draggy, quit Draggy fully, and open it again.
- On Windows, `netstat -ano | findstr :11435` shows which process holds the port. On macOS and Linux, `lsof -i :11435` does.
- Restarting the computer clears anything left over.

### Not enough memory to run the model {#out-of-memory}

The model and its context do not fit in the memory available, and how to make them fit.

#### What it means

A model needs room for its weights and for the context it is working through, in your graphics card's memory or, without one, in system memory. The engine asked for more than was free and was refused.

#### What to do

- Choose a smaller model, or a smaller quantization of the same one. The tables in [the documentation](doc:models) show what fits which hardware.
- Lower the **Context window** in `Settings → Models`.
- Close programs that use the graphics card, such as games, video editors, and other AI tools, then try again.

### The engine does not support this model yet {#unsupported-architecture}

The model belongs to a family this version of the engine cannot run.

#### What it means

Every model belongs to a family, its architecture, and the engine has to know how to run that family. A model released after the engine version Draggy uses may be of a kind the engine has never seen, and it refuses to load it.

#### What to do

- Update Draggy. The engine is a llama.cpp release, and support for a new family arrives in newer releases.
- Choose a model from a family the engine already runs, such as one in the model tables in the documentation.

### The engine could not read a tool call {#tool-call-unreadable}

A tool call in the conversation is malformed, and how to get past it.

#### What it means

A model uses a tool by writing a structured call: the tool's name and its arguments. The engine checks every call in the conversation before it answers, and when one is malformed, for example a call with no type or with arguments it cannot parse, it refuses the whole request rather than guess.

The bad call may be one the model has just written, or one that is already in the history of the chat, in which case sending again fails the same way.

#### What to do

- Send the message again. A one-off slip usually does not repeat.
- Start a new chat if it keeps failing. That removes the malformed call from the history.
- Use a larger model, or switch some tools off. A small model with many tools on may not call them reliably.

### The engine reported a problem Draggy does not recognise {#unknown-engine-error}

The engine said something Draggy has no explanation for yet.

#### What it means

The engine reported a problem that Draggy has no plain-words explanation for. The message repeats the engine's own words after *reported a problem*, so that nothing is hidden from you.

#### What to do

- Send the message again, and start a new chat if it repeats.
- Try another model. If the problem follows one model, it is that model.
- Search for the engine's words, and tell us about them below. Each one we hear about can be explained here.

### Not enough memory for the colibri engine {#colibri-out-of-memory}

The model needs more memory than this computer has free, and how to free some.

#### What it means

colibri is Draggy's engine for large Mixture-of-Experts models that do not fit in memory. It reads parts of the model from your drive, so it runs slowly. This computer does not have enough free memory for the chosen model, so the engine refused to load it.

#### What to do

- Close other programs, especially ones that use a lot of memory, then try again.
- Lower the **Context window** in `Settings → Models`.
- Choose a smaller model. The tables in [the documentation](doc:models) show what fits which hardware.

### This colibri version cannot run the model {#colibri-unsupported-model}

The chosen model needs a newer or different version of colibri than the one installed.

#### What it means

colibri is Draggy's engine for large Mixture-of-Experts models. Each version of it can run only some models. The model you chose needs a version that is newer or different from the one installed, so the engine refused to load it.

#### What to do

- Choose another model in `Settings → Models`.

### Windows blocked the colibri engine {#colibri-blocked-by-windows}

Windows security settings stopped the engine from starting, and how to allow it.

#### What it means

colibri is Draggy's engine for large Mixture-of-Experts models. Windows refused to start it. Smart App Control may be on, and it blocks programs it does not recognise. Draggy does not change that setting, so the engine stays blocked until Windows allows it.

#### What to do

- Open Windows Security and look for a blocked item that names colibri. Allow it if it is there.
- Smart App Control is a Windows setting. Review it in Windows Security if you want to change how it treats new programs.
- Restart Draggy and try again.

### Not enough memory for the image model {#image-out-of-memory}

The image model needs more memory than is free, and how to make room.

#### What it means

An image model needs its own memory while it draws. The chat model, or other programs, may be using most of it. Draggy checks the requirement before it loads the image model and stops if there is not enough free.

#### What to do

- Unload the chat model, or close programs that use the graphics card, then try again.
- Choose a smaller image model.
- Restart the computer to clear memory held by earlier programs.

### The image engine could not be started {#image-engine-would-not-start}

Draggy could not start the image engine, or it stopped while starting or drawing.

#### What it means

The image engine is a separate program from the chat engine. Draggy could not start it, or it stopped during loading or drawing. When the cause is known, the message names it after the text above.

#### What to do

- Try again. Restart Draggy if it keeps failing.
- If the message names a library such as `libgomp.so.1` on Linux, install it and restart Draggy. The package is called `libgomp1` on Debian and Ubuntu and `libgomp` on Fedora.
- If the message says a library is missing but does not name it, reinstall the image engine in `Settings → Models`.
- Check that security software has not quarantined the engine. Allow it, then try again.

### This processor cannot run the image engine {#image-engine-unsupported-cpu}

The processor lacks an instruction the image engine needs, so it cannot run here.

#### What it means

The image engine uses a processor instruction that this CPU does not have. It cannot run on this computer, whatever the settings are.

#### What to do

- Image generation needs a computer with a newer processor.
- Text chat is not affected, since the image engine is separate from the chat engine.

## Model files {#models}

### A file the model needs could not be opened {#missing-model-file}

Part of the model is missing from the models folder.

#### What it means

The model, or a file it depends on, is not where Draggy expects it. It may have been moved or deleted by hand, or removed by a cleanup tool or antivirus program.

#### What to do

- Remove the model in `Settings → Models` and download it again, so every file it needs is put back.
- Do not move files out of the models folder. Draggy finds them by name and by where they sit.

### Part of a split model is missing {#model-parts-missing}

A model stored in several files needs every one of them.

#### What it means

Very large models are stored as several files, named like `model-00001-of-00004.gguf`. The engine opens the other parts itself and cannot start unless every one is in the same folder. Draggy checks for them before it starts, and this is what it found missing.

#### What to do

- Remove the model in `Settings → Models` and download it again to get every part. A partly finished download leaves the later parts absent.
- If you copied the files in by hand, copy all of the parts, not just the first.

### The model file is damaged or incomplete {#damaged-model-file}

The model file cannot be read as a model, usually because a download was cut short.

#### What it means

The engine reads a model file from its first byte, and it found something that is not a valid model, or a file that ends before it should. Usually a download was interrupted, the disk filled up, or the file is not a `.gguf` model at all.

#### What to do

- Remove the model in `Settings → Models`, then download it again.
- Check that the drive has room for it. The download needs the full size of the model.
- For the llama engine, only `.gguf` files work. Other formats have to be converted first.

### The model is still loading {#model-still-loading}

The engine is reading the model into memory and cannot answer yet.

#### What it means

A model has to be read from disk into memory before it can answer, and a large one takes a while. Until that finishes, the engine answers that it is loading. Nothing is wrong.

#### What to do

- Wait a moment and send the message again.
- If it never finishes, see [the model took too long to load](doc:error#load-timeout).

### This model cannot read images {#image-not-supported}

Why an attached image is refused, and how to get a model that can read it.

#### What it means

A model can only look at a picture if it has a second file beside it, called an image projector. Draggy downloads that file with the model when the repository has one, and starts the model with it. When the engine cannot load the projector, Draggy starts the model without it so text chat keeps working. From then on the model cannot take images, and sending one is refused with this message.

#### Why the projector may not load

The engine understands a fixed set of projector types. A projector of a type it does not know is refused. A few models ship one that only a modified build of llama.cpp can read, and say so on their own page. Draggy runs the standard llama.cpp release, so those models can be used for text but not for images.

#### What to do

- Send the message again without the image. The model still works for text.
- Choose a different vision model from the model list in `Settings → Models`.
- Restarting Draggy, or downloading the model again, makes Draggy try the projector once more. That is worth doing after Draggy has been updated.

### The conversation is too long for the model {#context-too-long}

The message no longer fits in the model's context window, and how to make room.

#### What it means

Every model has a context window: the amount of text it can hold at once. Your messages, its replies, tool results and attached files all count. This request is larger than the window the engine was started with, so the engine refused it.

#### What to do

- Start a new chat. The old one stays in your history.
- Lower the compaction limit in `Settings → Models` so Draggy folds up older messages sooner.
- Raise the **Context window** in the same place. A larger window needs more memory, so a model that fits comfortably may stop fitting; see [not enough memory](doc:error#out-of-memory) if that happens.
- Attach less at once. A long file or a large paste can fill a small window by itself.

### colibri could not read the model from disk {#colibri-disk-read}

The engine could not read the model files from the drive, and what to check.

#### What it means

colibri is Draggy's engine for large Mixture-of-Experts models. It reads parts of the model from the drive that holds the models folder while it runs. The read failed partway through, so the engine could not load the model. The drive may be disconnected or unreliable, or another program may be holding the file.

#### What to do

- Check that the drive holding the models folder is connected, then try again.
- Close programs that may be scanning or locking the model file, then try again.
- If it keeps failing, remove the model in `Settings → Models` and download it again.

### The model files are not in a format colibri reads {#colibri-model-format}

The files for the chosen model do not match a format colibri can load, and how to get a working copy.

#### What it means

colibri is Draggy's engine for large Mixture-of-Experts models, and it reads one specific model format. The files for the chosen model are damaged, incomplete, or not in that format, so the engine could not open them as a model.

#### What to do

- Remove the model in `Settings → Models`, then download it again.
- Check that the download finished. A download cut short can leave files that do not open.
- If you copied the files in by hand, replace them with a fresh download.

### The image model did not match its checksum {#image-model-damaged}

The downloaded image model failed its checksum, so Draggy removed it.

#### What it means

Draggy checks each downloaded image model against a checksum. This one did not match, so the file is incomplete or was changed, and Draggy removed it.

#### What to do

- Download the image model again in `Settings → Models`.
- Check that the drive has room for it. A full drive can cut a download short.
- If it fails again, try later on a stable connection.

## Providers {#providers}

### The provider could not be reached {#provider-unreachable}

Why Draggy got no answer, or only part of one, from a cloud provider or a local server, and what to check.

#### What it means

Draggy sent the message to the provider and got nothing back: no connection, a name that did not resolve, or a server that was not listening. For a cloud provider, that is usually the network. For a local server such as Ollama or LM Studio, it is usually the server not running.

The connection can also drop while the reply is being written. The text that already arrived stays in the chat, and the reply shows that the connection failed.

#### What to do

- Check that this computer is connected to the internet, then send the message again.
- For a local server, start it, then press **Scan** in `Settings → Providers`.
- For a custom server, check its **Address** under **Advanced** in the provider's row.
- A VPN, proxy or firewall can block one provider and not others. Try without it.

### The provider sent nothing for a long time {#provider-silent}

Why Draggy stopped waiting for a reply, and what to do about it.

#### What it means

The connection to the provider was open, but nothing came through it. Draggy waits ten minutes for a cloud provider and an hour for a server at an address of your own, such as Ollama or LM Studio. Any sign of life starts the wait again, so a model that thinks for a long time is not cut off while its provider reports back. The text that already arrived stays in the chat.

#### What to do

- Send the message again. If it keeps happening, the provider may be having trouble, so try another model.
- For a server of your own, check its window or log for an error, and restart it if it hangs.
- A long conversation takes a slow computer longer to read. A new chat or a smaller model answers sooner.

### The provider did not accept the API key {#provider-invalid-key}

Why a provider turns down the key Draggy sent, and how to put in a working one.

#### What it means

The provider answered, but refused the key. The key may have been mistyped, revoked, or made for another provider or another project on the same one.

#### What to do

- Create a new key on the provider's own site and copy it whole.
- In `Settings → Providers`, open the provider, paste the new key into **API key**, then press **Test**.
- If the test lists models, the key works. Send the message again.

### The provider account has no credit left {#provider-no-credit}

Why a provider stops answering when its account runs out of credit or quota, and what to do.

#### What it means

The key is valid, but the account behind it has no credit, no remaining quota, or no payment method. API keys are billed by the provider per use, apart from any subscription you have with them.

#### What to do

- Open the billing page on the provider's site and add credit or a payment method.
- If you pay for ChatGPT or Claude, sign in with that plan instead of a key, in `Settings → Providers`.
- Or pick a model on this computer from the model menu. It costs nothing.

### The provider is limiting requests {#provider-rate-limited}

Why a provider asks Draggy to slow down, and how long to wait.

#### What it means

The provider has a cap on how many requests or how much text an account can send in a minute. Draggy already waited and tried again. The cap was still reached, so it stopped rather than keep trying.

#### What to do

- Wait a minute, then send the message again.
- A long task in Code sends many requests. A higher tier on the provider's site raises the cap.
- Or switch to another provider or a model on this computer for now.

### The provider does not offer this model {#provider-model-not-found}

Why a provider no longer recognises a model, and how to choose another.

#### What it means

The provider did not recognise the model name. Providers retire models and rename them, and some models are only open to certain accounts.

#### What to do

- Choose another model in the model menu.
- In `Settings → Providers`, open the provider and press **Test** to fetch its current list.
- Untick the model there so it stops appearing in the menus.

### The model cannot use tools {#provider-tools-unsupported}

Why a server refuses a request that offers tools, and where to turn tools off for a model.

#### What it means

Draggy sent the model its tools, such as web search and running commands, and the server refused them. Some models were never trained to call tools, and some servers need tool calling switched on, such as vLLM with `--enable-auto-tool-choice` or llama.cpp with `--jinja`.

#### What to do

- If the server can call tools, switch that on and send the message again.
- If the model cannot, open `Settings → Providers`, open the provider, and turn off **Tools** next to the model. Code then works on **Plan only** with that model.
- Or choose a model that can use tools.
- If the message says that the model does not take tools together with a thinking level, set thinking to **Off** or **Auto**.

### The conversation is too long for this model {#provider-context-too-long}

Why a provider refuses a conversation past the model's limit, and how to carry on.

#### What it means

Every model reads a fixed amount of text at once. The conversation, with its files and tool results, has grown past what this model takes.

#### What to do

- Start a new chat. A short summary of the earlier one is often enough to carry on.
- Attach only the files the question is about.
- Or pick a model with a larger context from the model menu.

### The provider declined the request {#provider-refused}

Why a provider refuses to answer, and what changes the outcome.

#### What it means

The provider's own safety checks stopped the request. Each provider sets its own rules, and they can be stricter than the model would be by itself. Draggy does not filter anything here.

#### What to do

- Rephrase the request, or say more about what it is for.
- Try another provider, or a model on this computer.

### The provider is not available in your region {#provider-region-unavailable}

Why a provider refuses to serve some countries, and what is left to use.

#### What it means

The provider does not serve the country or region your connection appears to come from. That is their decision, and Draggy has no way around it.

#### What to do

- Use another provider that serves your region.
- Or use a model on this computer. It needs no provider at all.

### The provider reported a problem {#provider-unknown-error}

What to do when a provider fails in a way Draggy does not recognise.

#### What it means

The provider sent back an error Draggy has no article for. The message shows the provider's own words after its name, which usually say what went wrong.

#### What to do

- Read the provider's words in the message, and send the message again.
- Check the provider's status page.
- If it keeps happening, open an issue on GitHub with those words, without your key.

## Sign-in accounts {#accounts}

### The account is signed out {#account-signed-out}

Why a ChatGPT or Claude sign-in stops working, and how to sign in again.

#### What it means

Draggy reaches ChatGPT and Claude plans through each company's own tool, signed in with your account. That sign-in has ended: it expired, was revoked from the account's security page, or the password was changed.

#### What to do

- In `Settings → Providers`, under Accounts, sign in again.
- The browser opens the company's own sign-in page. Draggy has no password field for these accounts.

### The plan's allowance is used up for now {#account-limit-reached}

Why a ChatGPT or Claude plan stops answering for a while, and when it comes back.

#### What it means

A plan comes with an allowance for each stretch of time, set by the company. It has been used up. When the company says when it resets, the message gives the time.

#### What to do

- Wait for the reset, then send the message again.
- For ChatGPT, the row in `Settings → Providers` shows how much of each window is used.
- Meanwhile, pick another model from the menu: another provider, or one on this computer.

### The account's tool could not be started {#account-runtime-unavailable}

Why the tool that reaches a ChatGPT or Claude plan did not start, and how to get it running.

#### What it means

Each plan runs through the company's own tool: Codex for ChatGPT and Claude Code for Claude. Draggy downloads it once, the first time you sign in. This time the tool was missing, the download failed, or it stopped several times in a row.

#### What to do

- Check that this computer is connected to the internet, wait a moment, then send the message again.
- Sign out and in again in `Settings → Providers`. Signing in fetches the tool again when it is missing.
- Security software can block a newly downloaded program. Allow it, then try again.

## Still stuck {#still-stuck}

`Settings → Diagnostics → Open log folder` holds the logs. For a bug report, `Settings → Diagnostics → Export diagnostics` saves a zip file with them. It replaces your home folder and user name, but read it before you share it. [Open an issue](https://github.com/Lucki74/draggy/issues/new?template=bug_report.yml) with the message you saw and that file, or read [Troubleshooting](doc:troubleshooting).
