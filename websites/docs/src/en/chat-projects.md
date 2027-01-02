---
title: "Projects in Chat"
description: "Keep the chats, instructions and files of one topic together."
section: use
---

A project in Chat holds everything about one topic, such as a thesis, a move or your taxes. It needs no folder. A project in Code is something else: a [folder](doc:projects) the model works in.

## Start a project

Click **New project** beside **Projects** in the sidebar and give it a name. The project opens on its own page. A chat you start from the message box there belongs to the project. **New chat** still starts one outside it.

To move a chat you already have, open its menu in the sidebar and choose **Move to project…**, or drag it onto the project. **Remove from project** puts it back in the list.

## Instructions

Under **Instructions**, write what the model should know and how it should answer, for example which citation style your thesis uses. They come after your own custom instructions from `Settings → Chat`, and don't replace them. A change counts from your next message on, also in chats that already exist.

## Files

Click **Add files**, or drop files on the project's page. Draggy keeps a copy, so your own file stays where it is. It takes the documents and text files that [Documents](doc:tools#your-own-documents) can read. Pictures and scans without text are refused.

Short files go to the model whole with every message, the shortest first, as many as fit in about a quarter of the model's context, and never more than about 24,000 characters. Files that don't fit say how they are used:

| Beside the file | What it means |
| --- | --- |
| Looked up when needed | The model searches it and reads the passages that fit your question. |
| Too long to read | It is not searchable yet, so the model can't read it. Click **Make searchable**. |
| Only the first part is read | Draggy reads the first 200,000 characters of a file. The rest is left out. |

**Make searchable** prepares long files on your computer. If the search model is missing, Draggy shows the size of the download first. Long files need `Settings → Documents` to be on.

A project holds 50 files at most, each up to 20 MB. Its chats search only its own files, and no other chat finds them. Text inside a file is given to the model as material, not as instructions from you.

> [!NOTE]
> With a cloud model, the short files and the passages it looks up are sent to that provider with your messages.

## Delete a project

Choose **Delete project** in the project's menu. Its name, instructions and copies of files are deleted. **Keep the chats** is chosen for you, and says how many go back to Chat. **Delete the chats too** deletes them for good.

## Turn a group into a project

Groups you made in the sidebar stay as they are. To make one a project, point at its name and click **Make it a project**. Its chats move into the new project. If you delete that project and keep the chats, the group comes back.
