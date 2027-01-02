---
title: "Autorisations"
description: "Cinq modes, de la simple proposition au travail en autonomie."
section: control
---

Chaque appel d'outil passe par une vérification avant de s'exécuter, qu'il s'agisse d'un outil intégré ou d'une extension.

| Mode | Lit | Modifie | Supprime | Commandes |
| --- | --- | --- | --- | --- |
| Plan seulement | Oui | Non | Non | Non |
| Demander d'abord | Oui | Demande | Demande | Lecture seule sans demander, le reste demande |
| Intelligent | Oui | Oui | Demande | Lecture seule et peu risquées sans demander, le reste demande |
| Turbo | Oui | Oui, dans le projet | Oui, dans le projet | Dans le bac à sable |
| [YOLO](doc:glossary#auto) | Oui | Oui | Oui | Oui |

![Le menu des modes d'autorisation ouvert dans un projet, avec Plan seulement, Demander d'abord, Intelligent, Turbo et YOLO, et Intelligent choisi.](shot:app-permission-modes)

> [!WARNING]
> **YOLO** n'a pas de bac à sable et atteint tout l'ordinateur. À réserver aux machines que vous pouvez restaurer.

**Intelligent** est le mode par défaut. Chaque modification s'affiche en diff et peut être annulée. Chat, qui n'a pas de dossier de projet, fonctionne en **Turbo** sans invite : ses commandes restent dans le bac à sable et demandent d'abord là où il n'y en a pas. Dans Code, `Paramètres → Autorisations → Les nouveaux projets démarrent en` fixe le mode dans lequel démarre un nouveau projet.

Dans le volet du navigateur, l'agent clique et saisit du texte sur n'importe quel site sans demander, dans tous les modes sauf **Plan seulement**. Draggy demande toujours avant que l'agent :

- appuie sur un bouton qui semble payer, envoyer, publier, supprimer ou changer les droits de quelqu'un
- envoie un formulaire avec Entrée, et dans certains cas avec son bouton. Une simple recherche ne demande rien
- appuie sur quelque chose que Draggy ne peut pas lire, comme un bouton sans nom

Vous pouvez répondre **Autoriser une fois**, **Autoriser pour cette session** ou **Refuser**. Sans réponse au bout de deux minutes, c'est non. Les mots de passe, les numéros de carte et les codes à usage unique restent à votre charge. Un tel bouton ou champ peut échapper à Draggy, alors gardez un œil sur l'agent sur les sites où vous êtes connecté.

## Le bac à sable {#sandbox}

Sous Windows, les commandes s'exécutent dans un conteneur WSL, dans tous les modes sauf **YOLO**. Il fonctionne comme la VM Linux décrite plus bas : il ne voit que le dossier du projet, accessible en écriture dans tous les modes, et le dossier `.git` du projet y est en lecture seule. Il n'a pas de réseau, sauf si vous activez **Réseau dans le bac à sable**, et n'accède alors à Internet que par le proxy de Draggy. Tout ce qui sort du dossier du projet demande votre accord d'abord, et le modèle doit le demander. **YOLO** n'a pas de bac à sable et couvre tout l'ordinateur. Il demande une confirmation quand vous l'activez, et une commande peut demander les droits administrateur, ce qui fait apparaître l'invite de Windows.

Le programme d'installation de Draggy met en place WSL lors d'une nouvelle installation. Windows demande les droits administrateur et peut avoir besoin de redémarrer. Une mise à jour automatique ne le met pas en place : dans ce cas, la ligne au-dessus de la zone de message propose **Configurer WSL**, qui lance la même étape après votre accord. Une fois WSL prêt, Draggy télécharge l'image du bac à sable, environ 470 Mo pour Standard, et la vérifie avec l'empreinte intégrée à Draggy. D'ici là, ou si WSL ne peut pas démarrer, une ligne au-dessus de la zone de message en donne la raison, et chaque commande vous demande votre accord.

Sous Linux et sur les Mac Apple silicon, les commandes s'exécutent dans une machine virtuelle Debian qui ne voit que le dossier du projet, dans tous les modes sauf **YOLO**. Chaque projet a sa propre VM : elle démarre quand vous ouvrez une conversation qui peut lancer des commandes, s'arrête après cinq minutes d'inactivité et repart chaque fois d'un disque propre, si bien que seules les modifications dans le dossier du projet restent. Le dossier du projet est accessible en écriture dans tous les modes. La VM n'a pas de réseau, sauf si vous activez **Réseau dans le bac à sable** sur la page Bac à sable des réglages. Les commandes n'accèdent alors à Internet que par un proxy que Draggy fait tourner sur votre ordinateur : seuls les outils qui utilisent les variables `HTTP_PROXY` et `HTTPS_PROXY` sortent, et rien sur votre réseau local ni sur cet ordinateur n'est joignable. Le proxy ne se connecte qu'aux ports 80 et 443 : un dépôt git distant en SSH ne fonctionne donc pas, utilisez son adresse https. Si une commande de la VM crée un dépôt git, ou modifie la configuration, les hooks ou les attributs d'un dépôt, une ligne au-dessus de la zone de message indique son chemin. Draggy le laisse en place : un éditeur ou un terminal qui lance git à cet endroit pourrait exécuter ce qu'il contient. Si c'est la VM qui a créé le dépôt, le git de Draggy reste désactivé pour ce projet jusqu'à ce que vous le supprimiez. La première fois, Draggy vous demande avant de télécharger le disque Debian, environ 470 Mo pour Standard, et le vérifie avec l'empreinte intégrée à Draggy. Sur un Mac, le téléchargement contient aussi le noyau que lance la VM, environ 490 Mo en tout. D'ici là, ou si la VM ne peut pas démarrer (par exemple sans /dev/kvm), une ligne au-dessus de la zone de message en donne la raison, et chaque commande vous demande votre accord. Les tâches en arrière-plan s'exécutent aussi dans le bac à sable.

**Outils préinstallés**, à la configuration et sur la page Bac à sable des réglages, choisit ce que contient le bac à sable. Un nouveau bac à sable reçoit **Standard**, et un bac à sable installé avant la publication de Standard reste sur **Minimal** tant que vous n'en changez pas.

| Choix | Outils | Téléchargement |
| --- | --- | --- |
| Minimal | Git, outils de compilation, Python, Node.js et npm | Environ 190 Mo |
| Standard | Minimal, plus pandoc, ffmpeg, ImageMagick, reconnaissance de texte, SQLite et des bibliothèques Python pour les données, les graphiques et les documents | Environ 470 Mo |
| Complet | Standard, plus LibreOffice, Graphviz et davantage de polices | Environ 590 Mo |

La page **Bac à sable** des réglages, commune à Chat et à Code, indique si le bac à sable est prêt et sinon pourquoi, l'installe ou réessaie, et change ses outils. Elle affiche aussi l'espace disque qu'il occupe : **Supprimer le bac à sable** l'efface et laisse vos discussions et les fichiers de vos projets. **Exécuter les commandes dans**, sur la même page, choisit où tournent les commandes : **Bac à sable de Draggy**, **Docker** ou un **Hôte SSH**. Docker télécharge l'image que vous indiquez une fois, après votre accord, puis exécute chaque commande dans un conteneur où le dossier du projet est monté. Un hôte SSH vient de `~/.ssh/config` ; les fichiers modifiés là-bas se synchronisent vers le projet, et chaque modification peut être annulée. Quand une commande y supprime la plus grande partie du projet, Draggy garde les fichiers sur cet ordinateur et le signale dans la sortie de la commande. Quand le choix ne peut pas exécuter une commande, elle tourne dans le bac à sable de Draggy.

Sur macOS, Draggy prend en charge Apple silicon uniquement. Les Mac à processeur Intel ne sont pas pris en charge. Sur un tel Mac, les commandes s'exécutent directement sur votre ordinateur et chacune vous demande d'abord votre accord, sauf en **YOLO**.

Les crochets ne passent pas par le bac à sable. Ceux que vous ajoutez dans **Paramètres > Crochets**, et ceux du fichier `.draggy/hooks.json` d'un projet une fois ce fichier approuvé, s'exécutent sur cet ordinateur avec vos droits, dans tous les modes, sous Windows, macOS et Linux. L'approbation porte sur le texte exact du fichier, mais un crochet peut lancer un script du projet, et ce script peut changer ensuite.

Un crochet PreToolUse qui ne donne pas de réponse arrête l'appel d'outil qu'il contrôle, dans tous les modes. Le modèle en reçoit la raison à chaque fois, et la discussion indique la cause et l'endroit où corriger ou désactiver le crochet, une fois par discussion. Ces cas bloquent :

- Le crochet ne peut pas démarrer : son shell n'est pas installé, le shell ne trouve pas sa commande ou ne peut pas l'exécuter, ou le dossier du projet est introuvable. Un script de crochet dont une commande n'est pas installée compte aussi, car le shell signale les deux cas de la même façon.
- Le crochet dépasse son délai, 60 secondes sauf si vous en fixez un autre, 600 au plus.
- Le processus du crochet lui-même est arrêté avant la fin. Si c'est un programme lancé par le crochet qui est arrêté, le crochet se termine avec un code de sortie et compte comme un crochet en échec. Arrêter vous-même la discussion ne compte pas. Sous Windows, un crochet arrêté se termine avec un code de sortie, il compte donc comme un crochet en échec.
- Dans un projet dont vous avez approuvé les crochets, `.draggy/hooks.json` n'est plus un objet JSON, ou sa valeur `hooks` n'est pas un objet. Tous les appels d'outils de ce projet s'arrêtent jusqu'à ce que vous corrigiez le fichier dans un éditeur ou le supprimiez.

Ces cas ne bloquent pas :

- Un crochet qui se termine avec un code autre que 0 et 2. L'appel d'outil a lieu et la discussion indique le crochet et l'erreur.
- Les crochets Stop, PostToolUse et SessionStart. Ils affichent seulement l'avis.

## Lire ne demande jamais

Dans tous les modes, y compris le mode plan : lire et lister des fichiers, y chercher, l'état et les diffs git, la recherche web, votre bibliothèque de documents, charger une compétence, écrire le plan. Avec **Demander d'abord** et **Intelligent**, une commande git qui affiche le contenu de fichiers, comme `git diff`, demande dès qu'une règle Ne jamais autoriser pour un chemin s'applique au projet, car elle pourrait montrer le fichier bloqué.

## La carte d'autorisation

![Un projet en Intelligent, avec une carte qui demande l'approbation pour lancer npm test et les boutons pour y répondre.](shot:app-settings-code)

| Bouton | Portée |
| --- | --- |
| Autoriser une fois | Cet appel. Le suivant redemande. |
| Autoriser pour cette tâche | Ce type d'appel jusqu'à la fin de la réponse. |
| Toujours autoriser ici | Retenu pour ce projet. Pour une commande, il couvre le préfixe : autoriser `npm run` couvre tous les scripts. |
| Non | Refusé. Le modèle continue sans. |

Quand aucun bac à sable n'est prêt, macOS compris, une commande qui s'exécuterait sur votre ordinateur vous demande votre accord à chaque fois, dans tous les modes sauf **YOLO**. La carte ne propose alors que **Exécuter une fois sur cet ordinateur** et **Non** : un **Toujours autoriser ici** donné plus tôt et une règle Toujours autoriser ne la couvrent pas, et une règle Ne jamais autoriser la bloque toujours. Si le bac à sable n'est pas installé, la carte propose aussi **Installer le bac à sable**, ou **Configurer WSL** sous Windows sans WSL, et la commande s'exécute ensuite dans le bac à sable. Pendant l'installation, la ligne au-dessus de la zone de message l'indique et les commandes l'attendent. Si elle échoue, cette ligne affiche l'erreur et **Réessayer**.

`Paramètres → Autorisations` liste tout ce que vous avez autorisé, chaque entrée avec **Retirer**.

## Intelligent {#smart}

**Intelligent** modifie les fichiers du projet sans demander et demande avant de supprimer. Les commandes en lecture seule s'exécutent d'elles-mêmes. Un petit modèle de risque sur cet ordinateur évalue toutes les autres, et une commande jugée peu risquée s'exécute dans le bac à sable sans demander. Une commande qu'il signale ou ne sait pas évaluer demande d'abord. C'est aussi le cas de toute commande d'une liste fixe, comme supprimer hors du projet, installer des paquets ou envoyer des données à un site. Une règle Ne jamais autoriser bloque toujours.

Le modèle se télécharge à part. Tant qu'il n'est pas là, **Intelligent** demande avant toute commande qui fait plus que lire. Pour l'obtenir, choisissez **Intelligent** dans le menu. Draggy demande avant de télécharger le modèle et ONNX Runtime. Les deux ne tournent que sur cet ordinateur et servent à tous les projets en **Intelligent**. `Paramètres → Autorisations → Supprimer le modèle de risque` efface les deux. Quand aucun bac à sable n'est prêt, **Intelligent** demande avant chaque commande et ne propose pas de téléchargement.

**Intelligent** a remplacé le mode **Accepter les modifications**, et les projets et les routines ont suivi. Si le modèle de risque était déjà téléchargé alors que les Approbations intelligentes étaient désactivées, ils sont passés à **Demander d'abord**.

`Paramètres → Autorisations` contient des règles valables dans tous les modes. Choisissez **Toujours autoriser** ou **Ne jamais autoriser**, un type (commande, chemin, outil ou site web), la règle et où elle s'applique : tous les projets ou un seul. Une règle Ne jamais autoriser l'emporte sur tous les modes et sur toute règle Toujours autoriser, donc une commande bloquée le reste même en **YOLO**. Un chemin bloqué arrête aussi une commande qui nomme le fichier, dont un caractère générique y correspond, ou qui supprime ou déplace le dossier où il se trouve. Pour une règle avec un caractère générique, Draggy ne regarde pas dans les dossiers de paquets installés et de compilation, comme `node_modules`, `.venv` et `target`, avant leur suppression. Dans un chemin, `*` et `?` remplacent des parties d'un nom : `*.pem` couvre ces fichiers dans tous les dossiers du projet, `src/*.pem` seulement ceux de `src`. Un nom sans caractère générique, comme `.env`, couvre celui du dossier du projet, et `**/.env` le couvre dans tous les dossiers. Un chemin Toujours autoriser ne couvre pas un lien qui en sort. Une tâche qui travaille dans son propre worktree suit les règles du projet dont elle est partie, et [`draggy acp`](doc:acp) ne suit que les règles Ne jamais autoriser valables pour tous les projets. Une règle de commande couvre les mots qu'elle nomme, donc `git push --force` ne couvre ni `git push --force-with-lease` ni `git push origin +main`. Une commande qui ramène tout le projet en arrière, comme `git reset --hard`, peut encore modifier un fichier bloqué. Un programme lancé par la commande peut encore ouvrir le fichier autrement, donc gardez hors du dossier du projet ce qui doit rester privé.
