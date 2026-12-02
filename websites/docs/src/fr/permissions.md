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
| Accepter les modifications | Oui | Oui | Demande | Lecture seule sans demander, le reste demande |
| Turbo | Oui | Oui, dans le projet | Oui, dans le projet | Dans le bac à sable |
| [YOLO](doc:glossary#auto) | Oui | Oui | Oui | Oui |

![Le menu des modes d'autorisation ouvert dans un projet, avec Plan seulement, Demander d'abord, Accepter les modifications, Turbo et YOLO, et Accepter les modifications choisi.](shot:app-permission-modes)

> [!WARNING]
> **YOLO** n'a pas de bac à sable et atteint tout l'ordinateur. À réserver aux machines que vous pouvez restaurer.

**Accepter les modifications** est le mode par défaut. Chaque modification s'affiche en diff et peut être annulée. Chat, qui n'a pas de dossier de projet, fonctionne sans invite. Dans Code, `Paramètres → Code → Préférences → Les nouveaux projets démarrent en` fixe le mode dans lequel démarre un nouveau projet.

Le volet du navigateur demande avant que l'agent n'agisse sur un site : **Autoriser une fois** ou **Autoriser pour cette session**.

## Le bac à sable {#sandbox}

En dehors de **YOLO**, les commandes s'exécutent dans un bac à sable qui ne voit que le dossier du projet : une machine virtuelle Debian sous Linux, un conteneur WSL sous Windows. Tout ce qui sort du dossier du projet demande votre accord d'abord, et le modèle doit le demander. **YOLO** n'a pas de bac à sable et couvre tout l'ordinateur. Il demande une confirmation quand vous l'activez, et sous Windows une commande peut demander les droits administrateur, ce qui fait apparaître l'invite de Windows.

Chaque projet a son propre bac à sable : il démarre quand vous ouvrez une conversation qui peut lancer des commandes, s'arrête après cinq minutes d'inactivité et repart chaque fois d'un disque propre, si bien que seules les modifications dans le dossier du projet restent. Le dossier du projet est accessible en écriture dans tous les modes. Le bac à sable n'a pas de réseau, sauf si vous activez **Réseau dans le bac à sable** dans les réglages de Code. Les commandes n'accèdent alors à Internet que par un proxy que Draggy fait tourner sur votre ordinateur : seuls les outils qui utilisent les variables `HTTP_PROXY` et `HTTPS_PROXY` sortent, et rien sur votre réseau local ni sur cet ordinateur n'est joignable. Si une commande du bac à sable crée un dépôt git, ou modifie la configuration, les hooks ou les attributs d'un dépôt, une ligne au-dessus de la zone de message indique son chemin. Draggy le laisse en place : un éditeur ou un terminal qui lance git à cet endroit pourrait exécuter ce qu'il contient. Si c'est le bac à sable qui a créé le dépôt, le git de Draggy reste désactivé pour ce projet jusqu'à ce que vous le supprimiez. La première fois, Draggy vous demande avant de télécharger l'image Debian, environ 155 Mo, et la vérifie avec l'empreinte intégrée à Draggy. D'ici là, ou si le bac à sable ne peut pas démarrer (par exemple sans /dev/kvm sous Linux, ou avec la virtualisation désactivée sous Windows), une ligne au-dessus de la zone de message en donne la raison, et chaque commande vous demande votre accord. Les tâches en arrière-plan ne s'exécutent pas encore dans le bac à sable.

Sous Windows, le bac à sable a besoin de WSL. S'il manque, le programme d'installation de Draggy l'installe lors d'une première installation : Windows demande une fois les droits administrateur, puis un redémarrage. Après le redémarrage, Draggy télécharge l'image et termine la configuration tout seul. Les mises à jour ne demandent rien. Si vous avez refusé, ou installé en mode silencieux, la ligne au-dessus de la zone de message indique comment l'installer plus tard : relancez le programme d'installation, ou exécutez `wsl --install --no-distribution` dans un terminal ouvert en administrateur puis redémarrez Windows.

Les crochets ne passent pas par le bac à sable. Ceux que vous ajoutez dans **Paramètres > Code > Crochets**, et ceux du fichier `.draggy/hooks.json` d'un projet une fois ce fichier approuvé, s'exécutent sur cet ordinateur avec vos droits, dans tous les modes, sous Windows, macOS et Linux. L'approbation porte sur le texte exact du fichier, mais un crochet peut lancer un script du projet, et ce script peut changer ensuite. Si un crochet ne démarre pas, dépasse son délai ou échoue, l'appel d'outil a lieu quand même et la discussion indique le crochet et l'erreur.

## Lire ne demande jamais

Dans tous les modes, y compris le mode plan : lire et lister des fichiers, y chercher, l'état et les diffs git, la recherche web, votre bibliothèque de documents, charger une compétence, écrire le plan.

## La carte d'autorisation

![Un projet en Accepter les modifications, avec une carte qui demande l'approbation pour lancer npm test et les boutons pour y répondre.](shot:app-settings-code)

| Bouton | Portée |
| --- | --- |
| Autoriser une fois | Cet appel. Le suivant redemande. |
| Autoriser pour cette tâche | Ce type d'appel jusqu'à la fin de la réponse. |
| Toujours autoriser ici | Retenu pour ce projet. Pour une commande, il couvre le préfixe : autoriser `npm run` couvre tous les scripts. |
| Non | Refusé. Le modèle continue sans. |

`Paramètres → Code → Projets` liste tout ce que vous avez autorisé, chaque entrée avec **Retirer**.

`Paramètres → Code → Autorisations` contient des règles valables dans tous les modes. Choisissez **Toujours autoriser** ou **Ne jamais autoriser**, un type (commande, chemin, outil ou site web), la règle et où elle s'applique : tous les projets ou un seul. Une règle Ne jamais autoriser l'emporte sur tous les modes et sur toute règle Toujours autoriser, donc une commande bloquée le reste même en auto.
