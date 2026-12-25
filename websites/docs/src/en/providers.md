---
title: "Providers"
description: "Servers you run, cloud providers with an API key, and plans you already pay for."
section: providers
---

Draggy runs models on this computer by itself. `Settings → Providers` is where you add more: a server you already run, a cloud provider with an API key, or a ChatGPT or Claude plan you already pay for. Each has its own group in that list.

## API keys

Press **Add provider** and pick one: OpenAI, Anthropic, Google Gemini, xAI, DeepSeek, Mistral, Groq, Nebius, Novita, SambaNova, SiliconFlow, OpenRouter and others, or Custom for any OpenAI-compatible server. **Get a key** opens the provider's page for making one. Paste it into **API key** and press **Test**.

The page has two panes: providers on the left, the one you picked on the right. A provider can hold several keys. **Add another key** adds one, with an optional name, and **Use** picks the key Draggy sends.

The key is encrypted before it is saved. Windows protects the encryption key with your user account; on macOS it lives in `secrets.key` in Draggy's data folder, and on Linux in the [system keyring](doc:privacy#the-key-on-linux). On both it only works on the same machine.

## Accounts

ChatGPT and Claude take a sign-in instead of a key. Draggy reaches each plan through that company's own tool or protocol: Codex for ChatGPT and Claude Code for Claude. The sign-in page opens in your browser. Draggy has no password field for these accounts.

Adding OpenAI or Anthropic asks which way you want: **Sign in with your plan** or **Use an API key**.

## OpenRouter routing

OpenRouter sends each request to one of several hosts that run the same model. The **Routing** section on its page decides which host gets it. No other provider has this section.

| Mode | What it asks for |
| --- | --- |
| Flex | The cheapest host first, including slower flex capacity. Other hosts are still tried if it fails |
| Balanced | OpenRouter's own choice |
| Nitro | The fastest host first, including priority capacity, which can cost more |
| Exacto | Hosts that handle tool calls best |
| Custom | The service tier and order you set |

Changing the service tier or the order moves the mode to Custom. The same section limits price, speed and delay, picks which hosts are allowed and in what order, and can keep requests to hosts that store no data or don't train on it. A rule can leave a model with no host, and the request then fails.

The rules cover every OpenRouter model. To give one model its own, pick it in **These rules apply to**. The list holds the models in your picker. You can also change the mode from the model picker in a chat.

**What Draggy sends** shows the exact fields added to the request. Image generation doesn't use these rules.

## What goes where

| Group | Where the model runs | What it costs |
| --- | --- | --- |
| On this computer | This computer | Nothing |
| API keys | The provider's servers | Each request, billed by the provider |
| Accounts | The company's servers | Your plan's limits |

What each one sends, and to whom, is on the [privacy page](doc:privacy).
