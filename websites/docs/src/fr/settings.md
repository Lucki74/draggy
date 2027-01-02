---
title: "Paramètres"
description: "Chaque page de paramètres, et ce que chacune change."
section: customize
---

Cinq groupes : **Application**, **Modèles d'IA**, **Chat et Code**, **Connaissances et outils** et **Sécurité**. Le champ de recherche au-dessus trouve un réglage par son nom ou par un mot courant. `/settings` ouvre la page Chat ou la page Code, selon le côté où vous êtes.

## Application

| Page | Contient |
| --- | --- |
| Général | Langue de l'interface (anglais, français, espagnol ou russe), la ligne de vitesse et mémoire sous chaque réponse, et sur macOS et dans l'AppImage Linux, l'outil en ligne de commande, qui crée le lien `draggy` pour [`draggy acp`](doc:acp). Sous **Mises à jour** : la version de Draggy et de ses composants, **Rechercher des mises à jour**, **Mise à jour automatique au démarrage**, et le **Canal** : **Versions publiées**, ou **Main (versions de développement)** pour la dernière build de développement dès sa sortie |
| Apparence | Thème, couleur d'accent et taille du texte : voir [Apparence](doc:appearance) |
| Utilisation et coûts | Coût, tokens et réponses dans le temps, part utilisée des limites de chaque abonnement, vitesse par modèle, budgets et prix modifiables. Les réponses locales sont facturées au tarif OpenRouter du modèle sur lequel elles reposent |
| Données | Ce qui est stocké, et l'effacement de l'historique |
| Accès à distance | L'association d'un téléphone ou d'un autre ordinateur, les appareils déjà associés et le relais |
| Diagnostics | Le dossier des journaux, et Exporter les diagnostics pour un signalement de bug. L'export remplace votre dossier personnel et votre nom d'utilisateur |

![Les paramètres généraux de Draggy : langue, et l'interrupteur qui affiche la vitesse et la mémoire pendant qu'il répond.](shot:app-settings-general)

Quand une réponse qui a pris plus de quelques secondes est prête, ou que Draggy a besoin de votre autorisation ou d'une réponse, et que sa fenêtre est en arrière-plan, une notification système affiche le titre du chat. Cliquez dessus pour ouvrir ce chat. **Me prévenir quand une réponse est prête**, dans Général, la désactive.

**Empêcher la mise en veille**, dans Général, empêche l'ordinateur de se mettre en veille tout seul pendant qu'une réponse ou une routine est en cours. Ce réglage est désactivé par défaut, et fermer le capot met toujours l'ordinateur en veille.

## Modèles d'IA

| Page | Contient |
| --- | --- |
| Fournisseurs | Serveurs sur cet ordinateur, clés d'API et connexions avec un abonnement |
| Modèles | Chaque modèle installé, le navigateur Hugging Face pour en ajouter, [la fenêtre de contexte](doc:glossary#context-window), [la limite de compactage](doc:glossary#compaction) et un bouton Décharger, ainsi que le modèle d'image (local ou cloud), la taille des images et le **Modèle annexe** |
| API | Une API compatible OpenAI sur cet ordinateur, désactivée par défaut |

## Chat et Code

| Page | Contient |
| --- | --- |
| Chat | Le modèle de Chat, son effort de réflexion, son accès au web et ses instructions personnalisées |
| Code | La même chose pour Code, plus **Sous-agents**, **Modèles des sous-agents** et les serveurs de langage. [Sous-agents](doc:chat-and-code#subagents) explique les deux premiers |
| Parler | La voix, sa vitesse et la façon dont vous parlez à Draggy : voir [Mode vocal](doc:voice) |
| Projets | Le nom, le dossier, le mode de permission et le fichier `AGENTS.md` ou `DRAGGY.md` de chaque projet |
| Routines | Des tâches lancées à heures fixes |
| Crochets | Vos propres commandes lancées autour des appels d'outils : voir [Autorisations](doc:permissions) |

Les instructions personnalisées sont ajoutées à chaque conversation de ce côté.

## Connaissances et outils

| Page | Contient |
| --- | --- |
| Web | Le moteur de recherche à utiliser, le navigateur de l'agent et ce qu'il peut y faire, et la recherche approfondie : si le modèle peut la lancer, combien de temps elle peut durer et quand ses pages et ses notes enregistrées sont supprimées |
| Documents | **Utiliser mes documents**, les dossiers où chercher et le modèle d'embedding |
| Mémoire | **Utiliser la mémoire**, **Enregistrer de lui-même**, et ce que l'assistant retient de vous et de vos projets, que vous pouvez ajouter, modifier et supprimer |
| Extensions | Serveurs, serveurs distants et compétences |

La page Documents indexe un dossier de documents par le sens, pour que les recherches dans Chat retrouvent les passages pertinents. L'indexation demande un modèle d'embedding. Draggy utilise celui que vous avez choisi, ou en choisit un adapté à votre carte graphique, et le télécharge la première fois que vous ajoutez un dossier. Quand un autre modèle prend le relais, les dossiers déjà ajoutés sont indexés à nouveau avec lui.

## Sécurité

| Page | Contient |
| --- | --- |
| Autorisations | Le mode dans lequel démarrent les nouveaux projets, le modèle de risque du mode **Intelligent**, et ce qui est toujours autorisé ou jamais : voir [Autorisations](doc:permissions) |
| Bac à sable | Si les commandes tournent dans un bac à sable, lequel, et ce qui y est installé : voir [Autorisations](doc:permissions) |

## Accès à distance {#remote-access}

Ouvrez `Paramètres → Accès à distance`, cliquez sur **Associer un appareil**, puis scannez le QR code avec l'appareil photo de votre téléphone ou ouvrez le lien sur l'autre appareil. Un code sert une seule fois et expire au bout de 10 minutes. L'ordinateur doit rester allumé, avec Draggy ouvert, pendant que vous l'utilisez d'ailleurs.

Sur un téléphone, il y a quatre onglets : **Chat**, **Code**, **Modèles** et **Extensions**. Sur un ordinateur portable, les sessions s'affichent à côté de la conversation. Depuis l'un ou l'autre, vous pouvez :

- Lancer, continuer et arrêter des discussions et des sessions de code, joindre des photos, et changer le modèle, l'effort et le mode de permission.
- Lire les fichiers d'un projet, relire ses modifications, les valider dans un commit et changer de branche.
- Utiliser un terminal dans le dossier du projet.
- Activer ou désactiver vos serveurs MCP et vos compétences.

Quand l'agent demande une autorisation, n'importe quel appareil associé peut répondre **Autoriser une fois**, **Cette session** ou **Refuser**. Les paramètres, les clés API et **Toujours autoriser ici** restent sur l'ordinateur.

**Révoquer** retire un appareil et **Tout révoquer** les retire tous. Désactiver **Autoriser l'accès à distance** ferme la connexion.

Les messages sont chiffrés de bout en bout et le relais ne voit que des données chiffrées. Draggy utilise `relay.draggy.org`, ou un relais que vous hébergez vous-même, à indiquer sous **Avancé**. Le relais sert aussi la petite page qui ouvre la connexion : utilisez-en un de confiance.

## L'API locale

Elle écoute en boucle locale uniquement, sur `127.0.0.1:11500` sauf si vous changez le port. Les requêtes doivent porter la clé, comme jeton Bearer ou dans `x-api-key`. Une requête avec un en-tête `Origin`, comme en envoie une page web, est refusée, sauf si vous ajoutez cette origine sous **Accès**. La même section permet d'utiliser les routes Ollama sans la clé. Elle sert `/v1/chat/completions`, `/v1/completions`, `/v1/embeddings`, `/v1/responses`, `/v1/messages`, `/v1/models` et les routes Ollama sous `/api`.
