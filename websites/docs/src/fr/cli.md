---
title: "Ligne de commande"
description: "Lancer l'agent depuis un terminal ou un script avec draggy run : options, codes de sortie et événements stream-json. Le servir à un éditeur avec draggy acp."
section: reference
---

## Installation

> [!PLATFORMS]
> - Windows: Le programme d'installation propose une case, cochée par défaut, pour installer l'outil en ligne de commande `draggy`. Il place `draggy.exe` dans le dossier `bin` du dossier d'installation, `%LOCALAPPDATA%\Draggy\bin` par défaut, et ajoute ce dossier à la fin de votre `Path` utilisateur : un `draggy` placé plus tôt dans le `Path` reste prioritaire. Les mises à jour conservent votre choix, et une mise à jour depuis Draggy à partir d'une version antérieure installe l'outil. Pour le retirer plus tard, relancez le programme d'installation et décochez la case. La désinstallation retire le dossier du `Path`. Pour une installation silencieuse sans l'outil, lancez le programme d'installation avec `/S /NOCLI`. Les terminaux ouverts avant l'installation ne voient pas le changement.
> - macOS: Placez Draggy dans Applications, puis cliquez sur Installer à côté de Outil en ligne de commande dans Paramètres, Général. macOS vous demande votre mot de passe, puis `/usr/local/bin/draggy` pointe vers l'outil dans Draggy.app. Supprimer retire le lien. Si vous fermez la demande de mot de passe, Draggy affiche les commandes à lancer dans le Terminal à la place.
> - Linux: Le .deb et le .rpm installent `/usr/bin/draggy`. Avec l'AppImage, cliquez sur Installer à côté de Outil en ligne de commande dans Paramètres, Général. Draggy crée le lien `~/.local/bin/draggy` vers l'AppImage sans demander de mot de passe, et vous prévient quand `~/.local/bin` n'est pas dans votre `PATH`.

`draggy --version` affiche le numéro de build, sous la forme `draggy build N`.

`draggy run` lance l'agent sur une seule demande dans un dossier de projet, avec les outils de fichiers, les commandes et git en lecture seule, puis affiche la réponse. Il s'adresse à un fournisseur du catalogue intégré, avec une clé lue dans l'environnement. Il ne lit pas les clés enregistrées dans l'application et n'écrit rien dans son dossier de données.

```bash
draggy run -p openai -m gpt-4.1 "Fix the failing test in src/parse.rs"
draggy run -p custom --base-url http://127.0.0.1:8080/v1 -m my-model --output stream-json - < prompt.txt
```

Passez `-` comme demande pour la lire sur l'entrée standard. La clé vient de `DRAGGY_API_KEY`, ou de la variable propre au fournisseur, comme `OPENAI_API_KEY`. Un fournisseur local comme Ollama n'en a pas besoin.

## Options

| Option | Rôle | Par défaut |
| --- | --- | --- |
| `-p`, `--provider <id>` | Identifiant du fournisseur dans le catalogue | `ollama` |
| `-m`, `--model <id>` | Identifiant du modèle, ou définissez `DRAGGY_MODEL` | aucun |
| `--base-url <url>` | L'adresse du fournisseur, nécessaire pour `custom` | celle du catalogue |
| `--cwd <dir>` | Le dossier de projet où travaillent les outils | le dossier courant |
| `--tools <list>` | `all`, `none`, ou des noms d'outils séparés par des virgules | `all` |
| `--mode <mode>` | `plan`, `ask`, `accept-edits` ou `yolo` | `ask` |
| `--network` | Laisse les commandes de la VM du bac à sable accéder à Internet par un proxy. Sans effet avec `--mode yolo` | désactivé |
| `--max-turns <n>` | Nombre maximal de requêtes au modèle par exécution | |
| `--output <format>` | `text`, `json` ou `stream-json` | `text` |
| `--json` | Identique à `--output json` | |
| `--system <text>` | Instructions supplémentaires, ajoutées à celles de Draggy | |
| `--max-tokens <n>` | Limite la longueur de chaque réponse | |
| `--temperature <x>` | Température d'échantillonnage, de 0 à 2 | |
| `--timeout <secs>` | Arrête toute l'exécution au bout de ce délai | 600 |

Les outils sont `read_file`, `write_file`, `edit_file`, `run_command`, `git_status` et `git_diff`, avec les mêmes descriptions que celles que l'application donne au modèle. Sous Windows, la CLI n'exécute les commandes que dans le bac à sable : tant qu'il n'est pas installé, et en `yolo`, `draggy run` omet `run_command` et indique pourquoi.

## Modes

Les modes reprennent les [autorisations](doc:permissions) de l'application, à une différence près : Turbo n'existe pas, et `--mode turbo` est refusé.

- `plan` (**Plan seulement**) lit et refuse tout le reste.
- `ask` (**Demander d'abord**) demande avant chaque modification et chaque commande.
- `accept-edits` (**Accepter les modifications**) applique les modifications et demande avant les commandes.
- `yolo` (**YOLO**) ne demande rien et lance les commandes sur votre ordinateur, pas dans la VM.

Draggy pose la question dans le terminal. `y` autorise l'appel une fois, `a` autorise le même chemin pour le reste de l'exécution, et toute autre réponse le refuse. Pour une commande, il demande à chaque fois, et `a` n'existe pas. Quand l'entrée standard n'est pas un terminal, comme dans un tube ou un script, un appel qui demande une question est refusé et le modèle en apprend la raison.

> [!WARNING]
> Sous Linux et sur les Mac Apple silicon, les commandes s'exécutent dans une VM Debian qui ne voit que le dossier du projet, une fois que `draggy sandbox install` l'a installée (voir plus bas). `yolo` n'utilise jamais la VM : comme YOLO dans l'application, il lance les commandes directement sur votre ordinateur. Tant que la VM n'est pas installée, `run_command` les exécute directement sur votre ordinateur, avec vos droits, et `draggy run` indique pourquoi. Sous Windows, elles s'exécutent dans un conteneur WSL qui ne voit que le dossier du projet ; la CLI n'y a pas de shell à elle, donc elle n'en exécute aucune tant que le conteneur n'est pas installé, ni en `yolo`. Dans les deux cas, en `ask` et `accept-edits`, Draggy vous demande avant chaque commande, et `yolo` les lance sans demander. `DRAGGY_API_KEY` et la variable de clé du fournisseur, comme `OPENAI_API_KEY`, ne sont pas transmises aux commandes lancées sur votre ordinateur, et aucune de vos variables n'entre dans la VM.

## Bac à sable

`draggy sandbox` indique où s'exécutent les commandes. Sous Linux, `draggy sandbox install` télécharge le disque de l'invité (environ 155 Mo) depuis les versions publiées de Draggy, compare son empreinte SHA-256 à celle fixée dans Draggy, puis le décompresse avec `zstd`. Il faut un accès à `/dev/kvm`, et libkrun dans le dossier `krun` à côté du lanceur `draggy-sandbox`, où les paquets et l'AppImage le placent, ou dans le dossier indiqué par `DRAGGY_KRUN_LIB_DIR`. Sur un Mac Apple silicon, la commande télécharge aussi le noyau et l'initramfs de l'invité (environ 188 Mo en tout), vérifie chacun avec son empreinte SHA-256 fixée et décompresse le disque elle-même, sans `zstd`. Avec `--from <dir>`, les mêmes fichiers sont pris dans un dossier au lieu d'être téléchargés. La VM garde ses fichiers dans le dossier de données de Draggy.

Sous Windows, `draggy sandbox install` installe d'abord WSL s'il manque ou s'il est trop ancien pour les conteneurs. La commande vous le demande avant : Windows demande ensuite les droits d'administrateur, et WSL ne fonctionne qu'après un redémarrage de Windows. Après le redémarrage, relancez `draggy sandbox install`. Elle télécharge l'image (environ 155 Mo), vérifie son empreinte SHA-256 et l'importe dans votre propre session WSL : lancez-la donc avec votre compte, pas depuis un terminal ouvert en administrateur. `draggy sandbox` signale quand la virtualisation est désactivée ou que la plateforme de machine virtuelle n'est pas activée, car WSL ne peut alors pas démarrer.

Chaque projet a sa propre VM. Elle démarre avec l'exécution, s'arrête après cinq minutes d'inactivité et repart chaque fois d'un disque propre : seules les modifications dans le dossier du projet restent. La VM n'a pas de réseau, sauf si vous passez `--network`. Dans ce cas, les commandes n'accèdent à Internet que par un proxy que Draggy fait tourner sur votre ordinateur : seuls les outils qui utilisent les variables `HTTP_PROXY` et `HTTPS_PROXY` sortent, et rien sur votre réseau local ni sur cet ordinateur n'est joignable. Le proxy ne se connecte qu'aux ports 80 et 443 : un dépôt git distant en SSH ne fonctionne donc pas, utilisez son adresse https. Si une commande de la VM crée un dépôt git, ou modifie la configuration, les hooks ou les attributs d'un dépôt, `draggy run` indique son chemin sur stderr et le laisse en place : un éditeur ou un terminal qui lance git à cet endroit pourrait exécuter ce qu'il contient. Si c'est la VM qui a créé le dépôt, le git de Draggy reste désactivé pour ce projet jusqu'à ce que vous le supprimiez. La CLI utilise le lanceur `draggy-sandbox` indiqué par `DRAGGY_SANDBOX_LAUNCHER`, sinon celui qui se trouve à côté de `draggy`, sinon celui que Draggy installe : dans `Contents/Resources/sandbox` dans Draggy.app, ou dans `/usr/lib/Draggy/sandbox` avec les paquets.

## Codes de sortie

| Code | Signification |
| --- | --- |
| 0 | Terminé |
| 1 | Échec du fournisseur ou du réseau, ou sortie standard fermée |
| 2 | Utilisation : option invalide, fournisseur inconnu, clé manquante |
| 3 | Arrêt anticipé : la dernière réponse a atteint la limite de longueur |
| 4 | Délai dépassé (`--timeout`) |
| 5 | `--max-turns` atteint |
| 130 | Annulé avec <kbd>Ctrl</kbd>+<kbd>C</kbd> |

Un outil qui échoue ne change pas le code de sortie. Le modèle lit l'échec et continue.

## Sortie

`text` affiche la réponse au fil de l'eau, et le nom de chaque outil sur la sortie d'erreur. `json` affiche un seul objet à la fin de l'exécution : l'événement `result` décrit plus bas. `stream-json` affiche un objet JSON par ligne, de `start` à `result`.

## Événements stream-json

Voici la version 1 du schéma. La version figure sur la ligne `start` et augmente dès qu'un champ change de sens ou disparaît. Chaque événement a un `type`. Draggy ne recopie ni la demande ni la clé dans le flux. Ce qu'un outil lit ou ce que le modèle écrit y passe tel quel.

| `type` | Champs |
| --- | --- |
| `start` | `version`, `provider`, `model`, `mode`, `cwd`, `tools` |
| `message_delta` | `text` : le morceau suivant de la réponse |
| `reasoning_delta` | `text` : le morceau suivant du raisonnement du modèle |
| `tool_call` | `id`, `name`, `arguments` |
| `permission_request` | `tool`, `target`, `reason`, `decision` (`allow_once`, `allow_for_run` ou `deny`) |
| `tool_result` | `id`, `name`, `output` : ce que le modèle relit, refus compris |
| `result` | `stop_reason`, `exit_code`, `turns`, `usage`, `cost`, `text`, et `error` ou `notice` le cas échéant |

`stop_reason` vaut `done`, `failed`, `length`, `timeout`, `max_turns` ou `cancelled`, comme les codes de sortie. `turns` compte les requêtes au modèle. `usage` additionne toutes les requêtes : les tokens `input`, `output`, `reasoning`, `cache_read` et `cache_write`, chacun compté une fois. Un fournisseur qui ne détaille pas ses chiffres compte le raisonnement dans `output`. `cost` contient `micros` (millionièmes de dollar), `currency` et `source`, qui vaut `table`, `reported` ou `estimated`. Le prix vient de la grille tarifaire livrée avec Draggy, et `cost` vaut `null` quand le prix est inconnu, par exemple pour un serveur local ou un modèle absent de la grille. `notice` explique une réponse vide ou coupée, par exemple un modèle qui a dépensé tout son budget à raisonner.

```json
{"type":"start","version":1,"provider":"custom","model":"my-model","mode":"ask","cwd":"/home/me/project","tools":["read_file","write_file","edit_file","run_command","git_status","git_diff"]}
{"type":"tool_call","id":"call_0","name":"write_file","arguments":{"path":"out.txt","content":"x"}}
{"type":"permission_request","tool":"write_file","target":"out.txt","reason":"This changes something outside Draggy, so the user is asked first.","decision":"deny"}
{"type":"tool_result","id":"call_0","name":"write_file","output":"TOOL RESULT (write_file): Not allowed. This changes something outside Draggy, so the user is asked first."}
{"type":"message_delta","text":"I was not allowed to write the file."}
{"type":"result","stop_reason":"done","exit_code":0,"turns":2,"usage":{"input":200,"output":20,"reasoning":0,"cache_read":0,"cache_write":0},"cost":null,"text":"I was not allowed to write the file."}
```

## Éditeurs (ACP)

`draggy acp` met le même agent à la disposition d'un éditeur comme Zed, par l'[Agent Client Protocol](https://agentclientprotocol.com) (ACP). L'éditeur lance Draggy, lui envoie des messages JSON-RPC sur l'entrée standard et lit ses réponses sur la sortie standard. Draggy parle la version 1 d'ACP. Un éditeur qui ne parle qu'une version plus récente ne se connectera pas.

Il accepte les options de `draggy run` qui choisissent le modèle et l'agent : `-p`, `-m`, `--base-url`, `--tools`, `--mode`, `--network`, `--max-turns`, `--system`, `--max-tokens`, `--temperature` et `--timeout`, qui limite ici chaque demande. La clé vient des mêmes variables. L'éditeur envoie les demandes et le dossier de projet de chaque session : il n'y a donc ni demande, ni `--cwd`, ni `--output`.

- Le mode par défaut est `ask` : chaque modification et chaque commande devient une question d'autorisation dans l'éditeur. Vous pouvez autoriser l'appel une fois ou le refuser. Pour les outils de fichiers, vous pouvez aussi autoriser ce chemin pour le reste de la session. Pour une commande, il demande à chaque fois.
- Quand l'éditeur indique qu'il sait lire et écrire les fichiers, `read_file`, `write_file` et `edit_file` passent par lui : ils voient les modifications non enregistrées, et c'est l'éditeur qui enregistre le résultat. Sinon, ils travaillent sur le disque.
- Arrêter la réponse dans l'éditeur annule le tour, y compris une question d'autorisation encore ouverte.
- Les commandes s'exécutent comme avec `draggy run` : dans la VM du bac à sable sous Linux et sur les Mac Apple silicon une fois installée, sauf en `yolo`, sinon directement sur votre ordinateur ; sous Windows, uniquement dans le bac à sable.
- Les serveurs MCP que l'éditeur transmet avec une session démarrent avec elle et s'arrêtent quand Draggy se termine : les serveurs locaux (`stdio`) comme programmes dans le dossier du projet, et les serveurs distants en HTTP streamable avec les en-têtes que donne l'éditeur. Leurs outils s'ajoutent à ceux de Draggy. Draggy ne se fie pas à un serveur qui dit qu'un outil ne fait que lire : un tel appel demande l'autorisation comme le ferait une modification. Les serveurs en SSE sont ignorés, et Draggy indique quels serveurs n'ont pas démarré.
- Quand l'éditeur propose des terminaux, une commande qui s'exécute sur votre ordinateur s'exécute dans un terminal de l'éditeur dès que vous l'autorisez, et vous la suivez là. Les commandes de la VM du bac à sable restent dans la VM, et leur sortie revient sous forme de texte.
- Le menu des modèles de l'éditeur affiche le modèle choisi et les autres que Draggy connaît pour ce fournisseur : tous les modèles de l'application en cours d'exécution, ou les modèles habituels du fournisseur et ceux épinglés dans l'application. Le modèle que vous choisissez s'applique à partir de la demande suivante.
- Les images (PNG, JPEG, WebP et GIF, jusqu'à 20 Mo chacune) et les fichiers mentionnés avec `@` partent au modèle avec la demande. Un fichier mentionné de plus de 256 Ko est coupé, et le modèle est invité à lire la suite.
- Après chaque demande, Draggy enregistre la session dans le dossier `acp-sessions` de son dossier de données, à part des discussions de l'application, pour que l'éditeur puisse la rouvrir plus tard avec sa conversation.

Dans Zed, ajoutez Draggy comme agent personnalisé dans votre fichier de réglages, puis choisissez-le dans le menu de nouveau fil du panneau de l'agent :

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

Pas encore pris en charge : l'audio dans les demandes, les serveurs MCP en SSE et les appels d'outils des demandes précédentes. Une nouvelle demande ne voit que les demandes et les réponses précédentes, et le modèle relit donc un fichier quand il en a besoin.
