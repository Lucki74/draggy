---
title: "Éditeurs (ACP)"
description: "Utiliser l'agent de Draggy dans Zed ou un autre éditeur avec draggy acp : installation, connexion à un modèle, options, modes de permission, sandbox et outils."
section: reference
---

`draggy acp` met l'agent de code de Draggy à la disposition d'un éditeur comme Zed, par l'[Agent Client Protocol](https://agentclientprotocol.com) (ACP). L'éditeur lance `draggy acp`, lui envoie des messages JSON-RPC 2.0 sur l'entrée standard et lit ses réponses sur la sortie standard. Draggy parle la version 1 d'ACP : un éditeur qui ne parle qu'une version plus récente ne se connectera pas.

L'éditeur envoie les requêtes et le dossier du projet de chaque session, et affiche les demandes de permission de Draggy. `draggy acp` ne prend aucune requête de lui-même.

- `draggy acp --setup` choisit comment joindre un modèle, l'enregistre, puis se termine.
- `draggy --help` liste les options et les outils.
- `draggy --version` affiche le numéro de build, sous la forme `draggy build N`.

## Installation

> [!PLATFORMS]
> - Windows: Téléchargez `draggy-acp-windows-x86_64.zip` sur la [page Releases](https://github.com/Lucki74/draggy/releases/latest) et décompressez `draggy.exe` dans un dossier de votre `Path`, ou indiquez son chemin complet à votre éditeur. Il est lié à une bibliothèque C statique et n'a donc pas besoin du runtime Visual C++. L'installateur de Draggy n'installe pas `draggy.exe` et ne modifie pas votre `Path` ; une mise à jour retire la copie qu'une build précédente avait placée dans le dossier `bin`.
> - macOS: Téléchargez `draggy-acp-darwin-aarch64.tar.gz` sur la [page Releases](https://github.com/Lucki74/draggy/releases/latest). Il contient un seul programme `draggy` pour Apple silicon, signé ad hoc. Si Draggy est installé, vous pouvez aussi cliquer sur Installer à côté de Outil en ligne de commande dans `Paramètres → Général`. macOS vous demande votre mot de passe, puis `/usr/local/bin/draggy` pointe vers l'outil dans Draggy.app.
> - Linux: Le .deb et le .rpm installent `/usr/bin/draggy`. Avec l'AppImage, cliquez sur Installer à côté de Outil en ligne de commande dans `Paramètres → Général` : Draggy crée le lien `~/.local/bin/draggy` vers l'AppImage et vous prévient quand `~/.local/bin` n'est pas dans votre `PATH`. Sur les autres systèmes, téléchargez `draggy-acp-linux-x86_64.tar.gz` sur la [page Releases](https://github.com/Lucki74/draggy/releases/latest).

Chaque archive contient le seul programme `draggy`. Le fichier `SHA256SUMS.txt` de la même release liste le SHA-256 de chaque fichier, pour vérifier le téléchargement avant de le lancer.

## Utiliser Draggy dans Zed

Ajoutez Draggy comme agent personnalisé dans le `settings.json` de Zed, puis choisissez-le dans le menu de nouveau fil du panneau de l'agent :

```json
{
  "agent_servers": {
    "Draggy": {
      "type": "custom",
      "command": "draggy",
      "args": ["acp"]
    }
  }
}
```

Sans option, Draggy utilise ce que `draggy acp --setup` a enregistré, ou l'application Draggy en cours d'exécution (voir plus bas). Pour nommer un fournisseur et un modèle, ajoutez-les à `args` :

```json
{
  "agent_servers": {
    "Draggy": {
      "type": "custom",
      "command": "draggy",
      "args": ["acp", "-p", "openai", "-m", "gpt-4.1"],
      "env": { "OPENAI_API_KEY": "sk-..." }
    }
  }
}
```

Quand l'éditeur indique qu'il peut lancer une configuration dans un terminal, Draggy propose une méthode de connexion, `draggy-setup`. Si aucun modèle n'est encore joignable, la session répond par l'erreur ACP `AUTH_REQUIRED` (`-32000`), et l'éditeur peut lancer `draggy acp --setup` dans un terminal avec les mêmes options, puis réessayer.

## Se connecter à un modèle

`draggy acp --setup` pose une question à la fois dans le terminal : passer par l'application Draggy ou par un fournisseur. Pour un fournisseur, il demande lequel, son adresse s'il n'en a pas, sa clé API et le modèle. Il enregistre le choix dans `acp.json` dans le dossier de données de Draggy, et la clé, chiffrée, dans le trousseau de l'application (`secrets.bin`), si bien que l'application et `draggy acp` la partagent. Il n'affiche jamais la clé.

Chaque session choisit son modèle dans cet ordre :

1. `--provider` et `--model` sur la ligne de commande. Le modèle peut aussi venir de `DRAGGY_MODEL`.
2. Le fournisseur et le modèle de `acp.json`.
3. L'API locale de l'application Draggy en cours d'exécution.

`--provider` prend un fournisseur du catalogue de Draggy, comme `openai` ou `anthropic`, ou un fournisseur ajouté dans l'application. `--provider app` demande explicitement l'application en cours d'exécution. Draggy parle aux fournisseurs qui utilisent une clé API ou un serveur local. Les fournisseurs auxquels on se connecte avec un abonnement, comme ChatGPT ou Claude, sont refusés ici.

La clé API vient de la première de ces sources qui en a une :

1. `DRAGGY_API_KEY`.
2. La variable propre au fournisseur, `<PROVIDER>_API_KEY`, comme `OPENAI_API_KEY`.
3. Les clés enregistrées dans l'application Draggy ou par `draggy acp --setup`.

Un serveur local comme Ollama n'a besoin d'aucune clé.

Pour utiliser les modèles de l'application, activez **Servir une API compatible OpenAI sur cet ordinateur** dans `Paramètres → API`. Draggy parle alors à `http://127.0.0.1:11500/v1`, ou au port que vous y avez choisi, avec la clé que l'application a enregistrée. Sans `--model`, il utilise le **Modèle par défaut** de l'application, sinon un modèle local qu'elle liste. Avec **Lister les modèles cloud** activé, l'application liste aussi les modèles des fournisseurs que vous y avez connectés, abonnements ChatGPT et Claude compris, et `draggy acp` peut les utiliser à travers elle.

## Options

| Option | Effet | Par défaut |
| --- | --- | --- |
| `-p`, `--provider <id>` | Un fournisseur du catalogue, un fournisseur ajouté dans l'application, ou `app` | `acp.json`, sinon l'application |
| `-m`, `--model <id>` | Identifiant du modèle, ou définissez `DRAGGY_MODEL` | `acp.json`, sinon celui de l'application |
| `--base-url <url>` | L'adresse du fournisseur, nécessaire pour `custom`. Demande `--provider` | celle du fournisseur |
| `--tools <list>` | `all`, `none`, ou des noms d'outils intégrés séparés par des virgules | `all` |
| `--mode <mode>` | `plan`, `ask`, `accept-edits`, `turbo` ou `yolo` | `ask` |
| `--network` | Laisse les commandes de la VM sandbox atteindre l'internet public par un proxy | désactivé |
| `--max-turns <n>` | Nombre maximal de requêtes au modèle par requête de l'éditeur | |
| `--system <text>` | Instructions supplémentaires, ajoutées à celles de Draggy | |
| `--recipe <file>` | Démarre depuis un fichier `.draggy-recipe` : son invite, son mode et ses serveurs MCP | |
| `--recipe-value <name=value>` | Une valeur pour l'invite de la recette, à répéter pour chaque valeur | |
| `--recipe-servers` | Démarre aussi les serveurs MCP de la recette, avec les variables qu'ils nomment prises dans ce shell | |
| `--max-tokens <n>` | Limite la longueur de chaque réponse | |
| `--temperature <x>` | Température d'échantillonnage, de 0 à 2 | |
| `--timeout <secs>` | Arrête chaque requête au bout de cette durée. Le temps pendant lequel une demande de permission attend votre réponse ne compte pas | 600 |
| `--setup` | Choisit l'application Draggy ou un fournisseur, enregistre sa clé API, puis se termine | |
| `-h`, `--help` | Affiche l'aide | |
| `-V`, `--version` | Affiche le numéro de build | |

`--tools` ne filtre que les outils de Draggy. Les outils des serveurs MCP de l'éditeur sont toujours proposés.

## Modes de permission

Les modes correspondent aux [permissions](doc:permissions) de l'application, à deux différences près : `yolo` utilise toujours le bac à sable, et `accept-edits` remplace Intelligent, car `draggy acp` n'a pas de modèle de risque. L'éditeur peut passer de l'un à l'autre pendant une session (`session/set_mode`).

- `plan` lit le projet et ne change rien.
- `ask` demande avant chaque modification et chaque commande. C'est le mode par défaut.
- `accept-edits` modifie sans demander et demande avant les commandes.
- `turbo` modifie le projet et lance les commandes dans la sandbox sans demander. Il demande avant tout ce qui en sort.
- `yolo` ne demande rien.

Une demande propose **Allow once** et **Reject**. Pour un fichier du dossier du projet, elle propose aussi **Always allow this path in this session**. Les règles **Ne jamais autoriser** que vous avez enregistrées dans l'application pour tous les projets s'appliquent ici aussi.

Vos [crochets](doc:permissions) s'exécutent ici aussi : ceux que vous avez ajoutés dans l'application, et ceux du fichier `.draggy/hooks.json` du projet tant que son texte est celui que vous avez approuvé dans l'application. Draggy ignore un fichier que vous n'avez pas approuvé et le signale.

> [!IMPORTANT]
> Dans tous les modes, `yolo` compris, les commandes s'exécutent dans la VM sandbox quand elle est configurée. Sans sandbox, chaque commande vous demande d'abord, une par une, dans tous les modes sauf `plan`.

## La sandbox des commandes

`draggy acp` utilise la même sandbox que l'application, dans le même dossier de données. Configurez-la une fois dans l'application Draggy ; `draggy acp` ne la télécharge pas. Il démarre le niveau choisi dans l'application (Minimal, Standard ou Complet) et indique au modèle les outils qu'il contient. La documentation de Draggy y est montée en lecture seule.

- Linux et Mac Apple silicon : les commandes s'exécutent dans une VM Debian qui ne voit que le dossier du projet. Draggy trouve le lanceur `draggy-sandbox` à côté de `draggy`, dans l'application qui le fournit ou dans une application Draggy installée, ou à l'endroit que désigne `DRAGGY_SANDBOX_LAUNCHER`. Sous Linux, libkrun vient du dossier `krun` à côté du lanceur, ou du dossier que nomme `DRAGGY_KRUN_LIB_DIR`. Tant que la sandbox n'est pas prête, les commandes s'exécutent sur votre ordinateur, sous votre compte, une fois que vous avez autorisé chacune.
- Windows : les commandes s'exécutent dans un conteneur WSL qui ne voit que le dossier du projet. Tant qu'il n'est pas configuré, `run_command` est retiré, car `draggy acp` n'a pas de shell à lui sous Windows.

Quand les commandes ne passent pas par la sandbox, Draggy dit pourquoi au début de la session.

Les commandes de la VM n'ont pas de réseau, sauf si vous passez `--network`. Elles atteignent alors l'internet public uniquement par un proxy que Draggy fait tourner sur votre ordinateur, sur les ports 80 et 443 seulement. Avec `--network` et aucune sandbox prête, la session ne démarre pas.

`DRAGGY_API_KEY` et la variable de clé du fournisseur ne sont jamais transmises aux commandes ni aux serveurs MCP de votre ordinateur. Si une commande de la VM crée un dépôt git, ou modifie la configuration, les hooks ou les attributs d'un dépôt, Draggy indique son chemin dans un avis et le laisse en place, car un éditeur ou un terminal qui lance git à cet endroit pourrait exécuter ce qu'il contient.

## Outils intégrés

| Groupe | Outils |
| --- | --- |
| Fichiers et documents | `read_file`, `write_file`, `edit_file`, `create_file` |
| Commandes | `run_command`, et sur votre ordinateur seulement, les tâches de fond `task_output`, `task_list`, `task_stop`, `task_wait` et `task_input` |
| Git, en lecture seule | `git_status`, `git_diff` |
| Web | `search_web`, `read_url` |
| Plan | `update_plan` |
| Skills | `use_skill`, quand vous avez des skills installés |
| Vidéo | `video_info`, `video_view`, `video_frame`, quand `ffmpeg` et `ffprobe` sont à côté de `draggy` ou dans votre `PATH` |

Quand l'éditeur indique qu'il sait lire et écrire des fichiers (`fs.readTextFile` et `fs.writeTextFile`), les outils de fichiers passent par l'éditeur : ils voient les modifications non enregistrées, et l'éditeur enregistre le résultat. Sinon, ils travaillent sur le disque.

`search_web` n'a besoin d'aucune clé API de recherche. Comme la recherche web **Automatique** de l'application, il interroge plusieurs moteurs de recherche, quelques-uns à la fois, jusqu'à ce qu'une vague trouve des résultats.

La mémoire, le navigateur interactif et la génération d'images restent propres à l'application, et `draggy acp` ne les propose pas.

## Sessions et requêtes

- Le menu des modèles de l'éditeur liste le modèle choisi et les autres que Draggy connaît pour ce fournisseur. Un modèle que vous choisissez (`session/set_model`) s'applique à partir de la requête suivante.
- Après chaque requête, Draggy enregistre la session dans le dossier `acp-sessions` de son dossier de données, une base séparée des conversations de l'application. L'éditeur peut la rouvrir plus tard (`session/load`), avec sa conversation, ses appels d'outils et son mode.
- Les images partent au modèle avec la requête : PNG, JPEG, WebP et GIF, jusqu'à 20 Mio chacune et 10 par requête.
- Jusqu'à 64 fichiers mentionnés avec `@` partent aussi. Un fichier texte de plus de 256 Kio est coupé, et le modèle est invité à lire la suite.
- Arrêter la réponse dans l'éditeur (`session/cancel`) annule le tour, y compris une demande de permission encore ouverte.

## Serveurs MCP et terminaux de l'éditeur

Les serveurs MCP que l'éditeur transmet avec une session démarrent avec elle et s'arrêtent quand Draggy se termine, et leurs outils s'ajoutent à ceux de Draggy.

- Les serveurs locaux (`stdio`) s'exécutent comme des programmes dans le dossier du projet, sans les variables de clé API.
- Les serveurs distants en `http` streamable reçoivent les en-têtes que donne l'éditeur.
- Draggy ne croit pas un serveur sur parole quand il dit qu'un outil ne fait que lire : un tel appel est traité comme un outil qui modifie quelque chose.
- Les serveurs en `sse` sont ignorés, et Draggy indique ceux qui n'ont pas démarré.

Quand l'éditeur propose des terminaux (`clientCapabilities.terminal`), une commande qui s'exécute sur votre ordinateur, hors de la VM, tourne dans l'un des terminaux de l'éditeur une fois autorisée, pour que vous la suiviez. Sa sortie est limitée à 128 Kio. Les commandes de la VM sandbox restent dans la VM, et leur sortie revient sous forme de texte.

## Pas encore pris en charge

- L'audio dans les requêtes.
- Les serveurs MCP en SSE.
- La connexion directe à ChatGPT ou Claude. Passez par l'application Draggy en cours d'exécution.
