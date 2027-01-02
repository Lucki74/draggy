import { uiFill } from "./i18n";

/** What the backend says word for word, and the text that says it in the user's language. The replies stay in English
 * because the model reads the same ones. `backendErrors.test.ts` checks every sentence against the Rust source. */
export const BACKEND_ERRORS: Record<string, string> = {
  "That stopped on an internal error.": "backendBroken",
  "This conversation has no project folder.": "backendNoProjectFolder",
  "That path is outside the project.": "backendOutsideProject",
  "This repository's configuration could run programs, so Draggy will not read it.": "backendGitUnsafeConfig",
  "Git is not installed.": "backendGitMissing",
  "This folder is not a git repository.": "backendGitNoRepository",
  "Git did not say what went wrong.": "backendGitSilent",
  "This project has no folder.": "backendProjectWithoutFolder",
  "The check stopped.": "backendCheckStopped",
  "The project was not found.": "backendProjectNotFound",
  "A task cannot start a task of its own.": "backendTaskInTask",
  "The task could not be saved.": "backendTaskNotSaved",
  "This project is not a task worktree.": "backendNotATask",
  "The project this task came from is gone.": "backendTaskParentGone",
  "An index run is already in progress.": "backendIndexBusy",
  "That folder no longer exists.": "backendFolderGone",
  "That folder can't be read, or its drive isn't connected. What was already indexed from it is kept.":
    "backendFolderNotRead",
  "Those settings could not be read.": "backendStackUnreadable",
  "Embedding stopped: {message}": "backendIndexStopped",
  "The AI engine is not installed yet.": "backendEngineMissing",
  "The embedding model {shown} is not downloaded.": "backendEmbedModelMissing",
  "The embedding engine did not start.": "backendEmbedEngineFailed",
  "The embedding engine did not start: {reason}": "backendEmbedEngineReason",
  "Embedding failed: the server did not answer": "backendEmbedNoAnswer",
  "There is no server called \"{id}\".": "backendMcpUnknown",
  "A server called \"{id}\" already exists. Choose another name.": "backendMcpTaken",
  "A remote server has to be an https address, or a local one.": "backendMcpAddress",
  "That is not a valid npm package name.": "backendMcpPackage",
  "Not configured yet: {}.": "backendMcpNotConfigured",
  "A server's environment has to be a set of names and values.": "backendMcpEnvironment",
  "Draggy could not save the MCP settings.": "backendMcpNotSaved",
  "Draggy could not read the MCP settings. Try again.": "backendMcpUnread",
  "Draggy could not read your providers. Try again.": "backendProvidersUnread",
  "Draggy could not save your providers.": "backendProvidersNotSaved",
  "Draggy could not save the secret.": "backendSecretNotSaved",
  "Draggy could not read the API server's settings. Try again.": "backendApiUnread",
  "Draggy could not save the API server's settings.": "backendApiNotSaved",
  "Draggy could not read the saved keys. Try again.": "backendKeysUnread",
  "Draggy could not remove the saved key. Try again.": "backendKeyNotRemoved",
  "Unlock your keyring, then try again.": "backendKeyringLocked",
  "The system keyring does not answer, so Draggy can't open your saved keys.": "keyringUnreachable",
  "The system keyring no longer has the key to your saved keys. Restore the keyring, or see Privacy in the docs to start over.": "keyringMissing",
  "The key could not be stored.": "backendKeyNotStored",
  "That server is not a remote one.": "backendMcpNotRemote",
  "That server wants you to sign in first.": "backendMcpSignIn",
  "No server was found under that name.": "backendMcpNotFound",
  "Nothing answers at that address.": "backendMcpRefused",
  "The server's certificate is not one this computer trusts.": "backendMcpCertificate",
  "The connection to the server failed.": "backendMcpNoConnection",
  "request timed out": "backendMcpTimeout",
  "The server answered {status}: {}.": "backendMcpStatus",
  "The server answered {status}.": "backendMcpStatus",
  "The server gave no answer to {0}.": "backendMcpNoAnswer",
  "invalid json": "backendMcpNoServer",
  "Sign-in was refused.": "backendSignInRefused",
  "Sign-in was not finished in time.": "backendSignInTimeout",
  "The name must be lowercase letters, digits and hyphens, up to 64 characters.": "backendSkillName",
  "The description is empty.": "backendSkillNoDescription",
  "Draggy could not read which skills are on, so they stay off for now. Try again.": "backendSkillsUnread",
  "Draggy could not save the skill switch.": "backendSkillNotSaved",
  "The skill is larger than 64 KB.": "backendSkillTooLarge",
  "The skill's file has changed since you opened it, so nothing was saved. Copy your text and open the skill again.": "backendSkillChanged",
  "\"{0}\" is not a text file, so it cannot be read here.": "backendSkillNotText",
  "That skill could not be read.": "backendSkillUnreadable",
  "The description cannot be written in a skill file.": "backendSkillDescription",
  "A skill called {slug} already exists.": "backendSkillExists",
  "A recipe is at most {} KB.": "backendRecipeTooLarge",
  "Enter a Hugging Face repository as owner/name": "backendHereticRepository",
  "A build is already running": "backendHereticBusy",
  "Install the local engine first": "backendHereticEngine",
  "Heretic finished without saving a model": "backendHereticNoModel",
  "This system has no uv build": "backendHereticPlatform",
  "The network is not available": "backendNoNetwork",
  "The risk model is already installing": "backendRiskBusy",
  "This computer has no ONNX Runtime build": "backendRiskPlatform",
  "Terminals open inside a project, and this conversation has none.": "backendTerminalNoProject",
  "At most {MAX_SESSIONS} terminals can be open at once.": "backendTerminalLimit",
  "The terminal did not start.": "terminalFailed",
  "Docker is not installed.": "sandboxDockerMissing",
  "This computer's processor cannot run local voice.": "backendVoiceProcessor",
  "The voice files are already downloading.": "backendVoiceBusy",
  "Remote access is off.": "backendRemoteOff",
  "Draggy could not read the remote access settings. Try again.": "backendRemoteUnread",
  "Draggy could not save the remote access settings. The changes last until you quit.": "backendRemoteUnsaved",
  "The relay address must start with wss://.": "backendRelayAddress",
  "The relay key is not valid.": "backendRelayKey",
  "That checkpoint does not exist.": "backendCheckpointGone",
  "The chat database is not open.": "backendDatabaseClosed",
  "That chat is not saved yet.": "backendChatNotSaved",
  "The attachment \"{name}\" could not be read: {error}": "backendAttachmentUnread",
  "The models folder needs a full path": "backendModelsPath",
  "The image model folder already has another file called {filename}. Move or delete it, then download the model again.": "backendImageFileInTheWay",
  "There is no such change to undo.": "backendNoUndo",
  "There is no skill called \"{0}\".": "backendSkillMissing",
  "There is no {name}.": "backendFileMissing",
  "That folder does not exist.": "backendFolderMissing",
  "That path is outside the folder this conversation can reach.": "backendOutsideReach",
  "That is Draggy's own storage, which is not yours to edit.": "backendOwnStorage",
  "That file holds credentials, so Draggy does not open it. Tell the user what you need and let them do it.": "backendCredentials",
  "That is inside .git, where a change can make git run a program. Tell the user what you need and let them do it.": "backendGitFolder",
  "Something is already there.": "backendAlreadyThere",
  "Draggy does not delete folders. Name the files instead.": "backendNoFolderDelete",
  "That file is not text.": "backendNotText",
  "This file is not UTF-8 text, so Draggy will not write over it.": "backendNotUtf8",
  "That file is {} KB, over the {} KB a single read allows. Ask for part of it instead.": "backendFileTooLarge",
};

const SLOT = /\\\{(\w*)\\\}/g;

/** One matcher per sentence. A slot keeps its Rust name, and an unnamed one is called by its place. */
const MATCHERS = Object.entries(BACKEND_ERRORS).map(([sentence, key]) => {
  const names: string[] = [];
  const pattern = sentence.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(SLOT, (_, name: string) => {
    names.push(name || String(names.length + 1));
    return "([\\s\\S]+?)";
  });
  return { pattern: new RegExp(`^${pattern}$`), names, key };
});

/** A backend failure in the user's language, or in its own words when the table does not know it. */
export function backendError(failure: unknown): string {
  const text = (failure instanceof Error ? failure.message : String(failure ?? "")).trim();
  for (const { pattern, names, key } of MATCHERS) {
    const found = pattern.exec(text);
    if (found) return uiFill(key, Object.fromEntries(names.map((name, at) => [name, backendError(found[at + 1])])));
  }
  return text;
}
