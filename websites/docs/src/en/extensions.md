---
title: "Extensions and skills"
description: "MCP servers, remote servers, and a library of {{n:skills}} skills."
section: control
---

Draggy speaks the [Model Context Protocol](https://modelcontextprotocol.io), so it can borrow tools from [servers](doc:glossary#mcp-server) other people wrote. `Settings → Extensions` has **Servers**, **Remote** and **Skills**.

![Draggy running the proofreader skill to correct spelling and grammar in a sentence, listing every change made.](shot:app-skill-request)

## What a server actually is {#what-a-server-is}

A program. Draggy installs it with npm into its own folder and runs it directly, on your machine, as you, with whatever credentials you typed in. Install scripts are refused and no shell is involved.

No server is on by default, and every entry names the exact package with a link to npm. Switch one on only if you would run that package from a terminal.

## The catalogue

{{n:mcp}} servers: GitHub, GitLab, Sentry, Slack, Notion, Linear, Jira, PostgreSQL, MySQL, MongoDB, Kubernetes, Cloudflare, Stripe and more. Search the registry for anything else.

**Remote** servers run somewhere else and are reached over HTTPS. A local server also sends requests to the service it works with, such as GitHub. Remote servers sign in with OAuth and PKCE.

## Skills

A skill teaches the model how a job is done. {{n:skills}} ship with Draggy, with {{n:skillsOn}} on by default. Type `/` and its name to run one, or leave it to the model. The Word, Excel, PowerPoint and PDF skills and the `draggy-help` skill are always on and have no switch.

Deep research, Fact check, News brief and Trend scan read sources, keep them in a research library and cite them in the answer. Quotes not found on the page are marked, and each run lists its sources.

A skill is a folder with a `SKILL.md` in it:

```markdown
---
name: weekly-report
description: Writes the Friday status report from the week's notes. Use when the user asks for the weekly report.
---

# Weekly report

1. Ask for the week's notes if they are not in the conversation.
2. Sort every item into Done, In progress, Blocked or Next week.
```

The description is the only part the model sees when choosing, so make it say when to use the skill. Put yours in Draggy's skills folder, or in `.draggy/skills/` inside a project so it can be committed. `/skill-creator` drafts one with you.

## Remote access {#remote-access}

A phone or another computer can chat with Draggy through a relay. In `Settings → Extensions → Devices`, enter the address of a relay: run your own with `draggy-relay`, or use one you trust, because the relay also serves the page your phone opens. **Pair a device** shows a QR code that works once and expires after a few minutes. The relay passes only encrypted messages, and approvals come back to the device that sent the prompt. **Revoke** removes a paired device, and leaving the address empty turns remote access off.

## Recipes

A recipe bundles a prompt with its skills, MCP servers and settings in a `.draggy-recipe` file. **Import recipe** and **Export recipe** are on the Routines page. An import lists everything the recipe adds before any of it is added, and the recipe then runs as a routine. `draggy acp --recipe` starts an editor session from one.
