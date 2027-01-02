---
title: "Tools and capabilities"
description: "Search, the browser, documents, files and running code."
section: control
---

## Making files

Word from Markdown, PowerPoint with a heading per slide, Excel from CSV or HTML, and PDFs typeset by the browser engine. Attach any of them back and Draggy reads them. A scanned PDF has no text to extract, and Draggy says so.

The Word, Excel, PowerPoint and PDF skills are always on and cannot be switched off. The model loads the right one before it writes the file.

Executable and script file types are refused when a document is made or a file is opened. Scripts and installers open in their folder instead of running.

## Running code

The agent runs shell commands and scripts in the project folder through the terminal pane. On Windows, Linux and Apple silicon Macs they run in a [sandbox](doc:permissions#sandbox). Every command runs under the active permission mode, with output streamed into the terminal and transcript. A long one moves to a background task, which the model can read, wait for or stop. Commands can also run in a Docker container or on an SSH host; [the sandbox](doc:permissions#sandbox) explains how.

After an edit, the agent asks the file's language server for errors and fixes what it finds. Draggy finds the servers on your `PATH`, and **Language servers** in the Code settings lists them; install one to turn it on. **Report warnings** sends warnings to the agent as well as errors.

The repo map knows the project's symbols and what calls them, and the agent can search code with it.

## Worktrees

**New task in a worktree** gives a task its own git worktree and branch, so it works apart from your checkout. When the task ends, a card offers **Squash and merge**, **Fast-forward** or **Discard**.

## GitHub

The **GitHub** extension takes a personal access token. With it the agent can also open pull requests and read review comments, issues and CI logs, and a pull request card has a **Fix CI** button.

## The chat folder

Each conversation in Chat has its own folder. Files the model creates are saved there, and its commands run there, in the [sandbox](doc:permissions#sandbox) with no network once it is set up. The sandbox has Python 3, so scripts run there without installing anything. **Open chat folder** opens it in your file manager, the Files pane lists what is in it, and a file opens in a preview tab you can edit. The folder is removed with the chat.

## Your own documents

Point `Settings → Documents` at a folder and its contents are indexed on your machine, then searched by meaning. A [project in Chat](doc:chat-projects) can hold files of its own.

**Documents**, in a project's settings, adds folders that only that project's chats search. Chat and other projects never see them, and answers cite the sources they used. Embeddings run on Draggy's engine by default, or through an OpenAI-compatible API, and the index can live in Qdrant or Chroma.

## Turning things off

A tool that is not available right now is left out of the list the model sees. Web search is off when you set it to **Off**, and the web tools go with it.
