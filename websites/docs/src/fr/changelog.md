---
title: "Journal des modifications"
description: "Où trouver les notes de version et comment les versions sont numérotées."
section: reference
---

Chaque build de Draggy est une release sur GitHub, avec ses notes et ses installateurs : [versions de Draggy](https://github.com/Lucki74/draggy/releases).

## Build 21

- Les réponses peuvent contenir des dessins : pages, graphiques et scènes 3D s'affichent directement dans la discussion. Voir [Dessins et scènes 3D](doc:chat-and-code#drawings).
- **Blanc** est un nouveau thème clair dans `Paramètres → Apparence`.
- Les paramètres sont regroupés par sujet, et la recherche trouve n'importe quel réglage.
- **Me prévenir quand une réponse est prête**, dans Général, envoie une notification système quand une réponse est terminée ou que Draggy a besoin de vous.
- Le mode vocal parle anglais avec sept voix et propose d'appuyer pour parler. Talk répond maintenant aussi avec les modèles qui réfléchissent toujours d'abord.
- La réflexion et les appels d'outils s'affichent en lignes discrètes, le menu des modèles montre les logos, et un long texte collé devient une carte dans la zone de saisie.
- Les sous-agents peuvent travailler en même temps.
- La configuration permet de choisir le disque où sont rangés les modèles.
- Le panneau du navigateur bloque les publicités sur macOS et Linux.
- Sur macOS, les exports PDF ont des pages A4 numérotées.
- Les réponses en arabe et en hébreu s'affichent de droite à gauche.
- Together AI n'est plus proposé pour les images, car le service cesse d'en créer le 4 janvier. OpenAI arrête sa voix le 6 janvier, et Talk utilise alors une voix sur votre ordinateur.

## Build 20

- **Approbations intelligentes**, dans les paramètres Code, laisse un petit modèle de risque sur votre ordinateur lancer sans demander les commandes peu risquées du bac à sable. Ce qu'il signale ou ne sait pas évaluer demande toujours. C'est désactivé tant que vous ne l'activez pas et n'acceptez pas de télécharger le modèle.
- Les commandes peuvent tourner dans le bac à sable de Draggy, dans un conteneur Docker ou sur un hôte SSH de `~/.ssh/config`. Les commandes longues continuent en arrière-plan pendant que l'agent travaille, et les fichiers modifiés sur un hôte SSH reviennent sur votre ordinateur, avec annulation.
- Après une modification, les serveurs de langage présents dans le `PATH` signalent les erreurs à l'agent, et **Signaler les avertissements** ajoute les avertissements. **Serveurs de langage**, dans les paramètres Code, liste ceux que Draggy a trouvés.
- Un **Modèle annexe** fait les résumés, les titres et les sous-agents rapides sur un second moteur, à côté du modèle principal. Draggy le place sur le GPU ou le CPU selon la place, et prévient quand il n'y en a pas.
- **Nouvelle tâche dans un worktree** donne à une tâche son propre worktree git et sa branche. À la fin, une carte propose **Squash et fusionner**, **Avance rapide** ou **Abandonner**.
- L'extension **GitHub** demande un jeton d'accès personnel. Avec lui, l'agent peut aussi ouvrir des pull requests et lire les commentaires de revue, les issues et les journaux de CI, et la carte d'une pull request a un bouton **Corriger la CI**.
- La carte du dépôt connaît les symboles et leurs appelants, et l'agent peut s'en servir pour chercher dans le code.
- **Documents**, dans les paramètres d'un projet, ajoute des dossiers que seules les discussions de ce projet consultent, avec les sources citées dans les réponses. Les embeddings tournent par défaut sur le moteur de Draggy, ou passent par une API compatible OpenAI, et l'index peut vivre dans Qdrant ou Chroma.
- L'accès à distance permet à un téléphone ou à un autre ordinateur de discuter avec Draggy. On l'associe avec un QR code dans `Paramètres → Accès à distance`. Le relais ne transmet que des messages chiffrés, et tout appareil associé peut répondre à une demande d'approbation. Le bot Telegram n'existe plus.
- Les recettes regroupent une invite, ses skills, ses serveurs MCP et ses réglages dans un fichier `.draggy-recipe`. **Importer une recette** et **Exporter la recette** sont sur la page Routines, une recette peut tourner comme routine, et `draggy acp --recipe` ouvre une session d'éditeur à partir d'une recette.
- Sur macOS et Linux, le navigateur de l'agent tourne dans Chrome for Testing, que la configuration propose de télécharger. Le panneau du navigateur a des onglets, **Ouvrir dans le navigateur du système**, et **Mettre en pause**, **Arrêter** et **Reprendre la main** pendant que l'agent le pilote.
- **Sans limites** dans la zone de saisie demande des réponses sans refus. Les modèles cloud ne reçoivent que l'invite, et un modèle local peut utiliser une version sans restriction depuis Hugging Face, ou une version que Draggy construit sur votre ordinateur.
- **Exporter…** ouvre une fenêtre avec un format et des options pour les appels d'outils et la réflexion. **Importer une session** est en haut de la barre latérale.
- Un fournisseur peut avoir plusieurs clés API. **Ajouter une autre clé** en enregistre une, et **Utiliser** choisit celle qui sert.
- **Ajouter aux favoris** liste un modèle sous **Favoris** dans le menu des modèles.
- Une carte de sous-agent ouvre la conversation du sous-agent, et vous pouvez lui écrire pendant qu'il tourne.
- `Paramètres → Mises à jour` a un canal : **Versions publiées**, ou **Main (versions de développement)**.
- `Paramètres → Mémoire` active ou désactive la mémoire, et décide si Draggy enregistre des notes de lui-même.
- `draggy acp` accepte `--recipe`, `--recipe-value` et `--recipe-servers`.

## Build 19

- Les commandes de l'agent passent par un bac à sable qui ne voit que le dossier du projet, dans tous les modes sauf YOLO. Il n'a pas de réseau, sauf si vous activez **Réseau dans le bac à sable**, et n'atteint alors que l'internet public, par un proxy que Draggy fait tourner sur votre ordinateur.
- Sous Windows, le bac à sable est un conteneur WSL. Une nouvelle installation met en place WSL : Windows demande les droits d'administrateur et peut demander un redémarrage. Après une mise à jour depuis la build 18, la ligne au-dessus de la zone de message propose **Configurer WSL**.
- Sous Linux, le bac à sable est une petite machine virtuelle Debian qui a besoin de `/dev/kvm`. Les Mac Apple silicon font tourner la même machine virtuelle. Sur macOS, Draggy ne prend en charge que les Mac Apple silicon.
- Là où le bac à sable ne peut pas démarrer, la ligne au-dessus de la zone de message dit pourquoi, et chaque commande vous demande d'abord. YOLO exécute les commandes directement sur votre ordinateur.
- L'outil en ligne de commande `draggy` est fourni avec Draggy. L'installateur Windows vous demande s'il faut l'ajouter, les paquets .deb et .rpm le placent dans `/usr/bin`, et sur macOS et avec l'AppImage, **Outil en ligne de commande** dans `Paramètres → Général` l'ajoute.
- Les crochets lancent vos propres commandes avant et après les appels d'outils. L'agent peut confier une tâche à un sous-agent qui a son propre contexte, affiché comme une carte que vous pouvez arrêter.
- Les routines lancent une invite enregistrée selon un calendrier. Un bot Telegram peut parler à Draggy, avec les approbations sous forme de boutons.
- **Comparer des modèles** envoie une même invite à deux, trois ou quatre modèles et affiche les réponses côte à côte.
- **Revenir en arrière** ramène un chat et ses fichiers à un message précédent. Une session peut être exportée, et tout chat peut être copié dans une nouvelle conversation.
- Draggy peut retenir de courtes notes sur vous et vos projets, et vous pouvez les modifier dans l'éditeur de mémoire.
- `Paramètres → Extensions` a un onglet **Importer** qui copie les compétences, les instructions et les serveurs MCP de Claude Code et Codex. Les clés et les jetons ne sont jamais copiés.
- **Rechercher** dans `Paramètres → Fournisseurs` trouve les serveurs locaux comme Ollama, LM Studio et colibri sur les ports courants.
- Le moteur local se met à jour tout seul. Avec **Mise à jour automatique au démarrage** désactivée dans `Paramètres → Mises à jour`, Draggy n'installe rien au lancement et affiche un moteur plus récent avec un bouton **Installer**.
- L'onglet Statistiques montre la part d'un abonnement ChatGPT ou Claude que vous avez utilisée, même avant votre premier chat.
- Les longs chats se replient quand il reste un quart de la fenêtre du modèle. Les modèles locaux la comptent avec le tokenizer du moteur.
- La taille du texte se règle en pixels, de 7 à 16, et s'applique à tout le texte de l'app.
- **Ajouter des fichiers** accepte les vidéos. Les réponses peuvent dessiner des diagrammes Mermaid.
- Les images des réponses venant de Wikimedia, Pexels, Pixabay et Flickr s'affichent tout de suite. Les autres s'affichent après un clic.

### Corrections

- Le moteur téléchargé à la première utilisation vient d'une version de llama.cpp vieille d'au moins trois jours, et un fichier sans somme de contrôle publiée est refusé.
- Les chats sont de nouveau enregistrés dans la base de données de Draggy, y compris pendant une réponse, et les chats supprimés le restent.
- Les réponses coupées avant la fin ne s'affichent plus comme terminées.
- Échap sur une image ouverte ou dans les paramètres n'arrête plus l'agent. Sur une question en attente, il passe la question et le tour continue.
- Un message mis en file pendant une réponse attend la fin de toute la réponse, et une relance attend que son propre projet soit à l'écran.
- La modification d'un fichier qui n'est pas du texte UTF-8 est refusée au lieu d'abîmer le fichier. Les outils de fichiers ne peuvent plus rien changer dans un dossier .git.
- Arrêter fonctionne pendant qu'un modèle local lit encore une longue invite. Sous macOS et Linux, le serveur du modèle local ne tourne plus après la fermeture ou le plantage de Draggy.
- Les modèles Claude avec réflexion n'échouent plus au deuxième message ni sur **Régénérer**.
- Les outils MCP reçoivent les arguments de type liste et objet tels qu'ils ont été écrits, et les outils aux noms longs fonctionnent.
- Annuler Parler ferme le micro tout de suite, et les longues réponses dans une voix cloud ne sont plus coupées.
- Une page ouverte par l'agent dans le navigateur ne peut plus l'envoyer vers une adresse de votre ordinateur ou de votre réseau local.
- Sous Windows, une commande lancée en administrateur reste dans son dossier et sa sortie se lit correctement, et Git Bash ne laisse plus ses PATH et TEMP à la commande suivante.

## Build 18

- Les clés d'API s'enregistrent sur tous les Mac et systèmes Linux. Un fichier de clé lié à la machine les chiffre, sans trousseau système.
- Sur macOS, la fenêtre utilise les boutons du système, la fermer garde Draggy dans le Dock, et les serveurs MCP n'ajoutent plus de seconde icône au Dock.
- Les chats s'exportent en PDF, et l'export PDF fonctionne sur macOS.
- Les réglages proposent **Rechercher des mises à jour** et un **Shell par défaut** pour les nouveaux terminaux, qui sinon ouvrent votre shell de connexion.
- Les serveurs MCP s'installent avec le npm fourni avec Draggy.
- `Paramètres → Code → Autorisations` propose des règles **Toujours autoriser** et **Ne jamais autoriser** pour une commande, un chemin, un outil ou un site web, dans tous les projets ou un seul. Une règle Ne jamais autoriser vaut dans tous les modes, auto compris.
- Tout modèle peut être supprimé depuis `Paramètres → Modèles`, même celui en cours. Chaque rôle se rabat sur un modèle restant, et les modèles d'embedding n'apparaissent plus comme modèles de chat.

### Corrections

- La barre d'adresse et les boutons précédent et suivant du navigateur fonctionnent sur macOS et Linux.
- Les dossiers qui ne sont pas des dépôts Git ne remplissent plus le journal d'erreurs Git.

## Build 17

- Draggy tourne sur la même app Tauri sous Windows, macOS et Linux.
- Draggy est disponible sur macOS, pour les Mac Apple silicon sous macOS 14 ou plus récent. L'app est signée ad hoc : la première fois, faites un clic droit et choisissez **Ouvrir**.
- Linux reçoit une AppImage à côté des paquets .deb et .rpm.
- Chaque système se met à jour depuis son propre flux signé. Sous Windows, la build 16 ne peut pas se mettre à jour seule : installez la build 17 à la main une fois.
- Les outils vidéo sous macOS et Linux utilisent un ffmpeg intégré.
- Les modèles d'un fournisseur ajouté ont un interrupteur et sont activés par défaut.
- La fenêtre de contexte est lue depuis les listes de modèles de llama.cpp et vLLM.

### Corrections

- L'ajout d'un fournisseur Personnalisé (compatible OpenAI) fonctionne à nouveau.
- L'espace disque libre est juste sous macOS.
- Le chat reste visible quand le panneau latéral est élargi.
- Les recherches web ne reviennent plus vides quand un moteur affiche une vérification anti-robot.

## Build 16

- Les builds macOS étaient en pause ; cette build est sortie pour Windows et Linux.
- Les erreurs de téléchargement disent quoi faire en cas de disque plein, de dossier non accessible en écriture, de somme de contrôle invalide ou d'adresse bloquée.
- Les compétences activées au-delà de la 40e restent utilisables.

### Corrections

- Les téléchargements de modèles sous Windows n'échouent plus avec « URL refused by outbound security policy ».
- Fermer Draggy ou un plantage ne laisse plus tourner llama-server ni de processus shell.
- Les outils MCP qui se disent seulement en lecture demandent avant de s'exécuter, et les récupérations web s'arrêtent à 16 Mio.
- Quand plusieurs fichiers changent à la fois, tous sont pris en compte, et les canevas ouverts restent à jour.
- Entrée avec un éditeur de méthode de saisie, Échap dans les menus et le renommage, et Réessayer sur l'écran de plantage fonctionnent à nouveau.

## Build 15

### Corrections

- L'IA peut de nouveau lire les vidéos jointes.

## Build 14

- On peut joindre des vidéos à un chat.
- L'API locale parle les formats d'outils et de messages de Codex, Claude Code, Cline et Open WebUI.

### Corrections

- Les réponses dans les chats connectés avec un compte ne sont plus vides.
- Les appels d'outils et les messages de suivi dans les chats ChatGPT fonctionnent.
- Les appels de l'outil navigateur s'affichent comme terminés au lieu d'échoués.

## Build 13

- Draggy démarre dans une petite fenêtre qui cherche une mise à jour, la télécharge et redémarre sur la nouvelle version. **Démarrer sans mettre à jour** la saute.
- Après une mise à jour, la fenêtre de démarrage affiche la nouvelle version.

### Corrections

- Toutes les compétences de la bibliothèque intégrée sont installées.
- Les longs messages en alphabet non latin ne sont plus pris pour du binaire.

### Sécurité

- Les commandes lancées en administrateur ne passent plus par une fenêtre PowerShell cachée.

## Build 12

- Les réponses affichent les images générées ou trouvées sur le web. Cliquez pour ouvrir la visionneuse.
- Les modèles d'image cloud d'un fournisseur connecté apparaissent dans Réglages, à côté des modèles locaux.
- Le modèle vocal cloud et le nom de voix se choisissent dans les réglages Parler.
- Les statistiques valorisent les réponses locales au tarif OpenRouter du modèle, avec une ventilation par modèle.
- Une note de guidage peut être reprise, puis modifiée.
- La recherche signale les citations introuvables sur la page et liste les sources de chaque exécution.

### Corrections

- Le modèle cloud par défaut s'ouvre au démarrage.
- llama.cpp ne réutilise plus un contexte périmé.
- La recherche web pendant une recherche attend la fin du délai.
- Le volet navigateur s'ouvre lorsque l'agent visite une page.
- Le message « Chargement du modèle vocal » est corrigé.

### Sécurité

- Les adresses privées résolues par DNS sont bloquées.
- Davantage de types exécutables sont refusés.
- Les scripts et installateurs s'ouvrent dans leur dossier au lieu de s'exécuter.

## Build 11

Version 3.0.11, étiquette `b-11` sur GitHub.

- L'application Windows tourne sur Tauri au lieu d'Electron. Vos réglages, vos conversations et vos clés enregistrées sont conservés, et l'ancienne installation est supprimée après la mise à jour.
- Sous Windows, les commandes de l'agent s'exécutent dans un bac à sable qui voit le dossier du projet et les outils de votre PATH.
- npm, npx, vitest et les autres outils Node demandent une fois, puis s'exécutent hors du bac à sable, où ils fonctionnent.
- **Toujours autoriser ici** couvre un préfixe de commande : autoriser `npm run` couvre tous les scripts.
- Le panneau navigateur bloque plus de publicités, filtres scriptlet compris, et sa fenêtre détachée a sa propre barre.
- Les boutons de la fenêtre sont dessinés dans la barre de titre de l'application.

### Corrections

- Les commandes Node ne restent plus bloquées dans le bac à sable et ne sont plus relancées pendant des dizaines d'étapes.
- L'invite administrateur du bac à sable apparaît une fois par ordinateur, et non à chaque lancement.
- Les commandes dans le bac à sable peuvent lister les dossiers au-dessus du projet, donc PowerShell et `dir` y fonctionnent.

## Build 10

Version 3.0.10, étiquette `b-10` sur GitHub.

- Draggy se met à jour tout seul sous Windows, macOS et Linux. Il vérifie à chaque lancement, dans un délai de 4 secondes, puis toutes les six heures. Une mise à jour trouvée s'installe dans une petite fenêtre « Updating Draggy », puis l'application redémarre. Un résultat tardif s'installe à la fermeture, ou depuis un avis de redémarrage que vous pouvez fermer. Il n'y a plus de réglage des mises à jour.
- macOS télécharge lui-même le zip, vérifie son SHA-256 et remplace le bundle de l'application après la fermeture de Draggy. Si le dossier n'est pas accessible en écriture, la page de la version s'ouvre à la place.
- Linux télécharge et vérifie la mise à jour en arrière-plan, puis installe le .deb ou le .rpm avec pkexec depuis l'avis de redémarrage. Flatpak ne fait rien. Sans pkexec, la page de la version s'ouvre.
- Les versions contiennent un fichier SHA256SUMS.txt.
- Chaque appel d'outil s'affiche en direct dans le chat : son nom et ses arguments apparaissent pendant que le modèle les écrit, et ses étapes restent dans le chat quand vous le rouvrez.
- Les appels d'outils en lecture seule s'exécutent en parallèle.
- Deep research, Fact check, News brief et Trend scan lisent des sources, les gardent dans une bibliothèque de recherche et les citent dans la réponse.
- Les tours de l'assistant sont refaits : le travail d'un tour se replie en un seul résumé. Les volets de différences, l'historique et le graphe git sont retravaillés sur toutes les plateformes.
- Le russe remplace le chinois comme langue de l'interface. Les écrans de l'application sont en anglais, français, espagnol et russe.
- Les cartes graphiques AMD utilisent automatiquement la version ROCm de llama.cpp lorsqu'elle est publiée. Il n'y a pas de réglage pour cela.

### Corrections

- Suppression du fournisseur de compte Gemini.

## Numéros de version

Une release a un numéro de build et une version. La build 11 est la version 3.0.11 et porte l'étiquette `b-11` sur GitHub. Une build faite à partir des sources a la version 3.0.0, que Draggy affiche comme version de dév. Cette version n'est jamais publiée.

À partir de la build 19, le nom de l'installateur Windows contient la version, comme `draggy_3.0.19_setup.exe`.

## Obtenir une nouvelle version

Draggy se met à jour tout seul sous Windows, macOS et Linux. [Installation](doc:installation#updates) donne les détails.
