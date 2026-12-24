---
title: "Paramètres"
description: "Chaque page de paramètres, et ce que chacune change."
section: customize
---

Trois groupes. **Application** concerne Draggy dans son ensemble, **Chat** et **Code** chacun son côté. `/settings` ouvre celui où vous êtes.

## Application

| Page | Contient |
| --- | --- |
| Général | Langue de l'interface (anglais, français, espagnol ou russe), la ligne de vitesse et mémoire sous chaque réponse, et sur macOS et dans l'AppImage Linux, l'outil en ligne de commande, qui crée le lien `draggy` pour [`draggy acp`](doc:acp) |
| Apparence | Thème, couleur d'accent et taille du texte : voir [Apparence](doc:appearance) |
| Mises à jour | La version de Draggy et de ses composants, **Rechercher des mises à jour**, **Mise à jour automatique au démarrage**, et le **Canal** : **Versions publiées**, ou **Main (versions de développement)** pour la dernière build de développement dès sa sortie |
| Modèles | Chaque modèle installé, le navigateur Hugging Face pour en ajouter, [la fenêtre de contexte](doc:glossary#context-window), [la limite de compactage](doc:glossary#compaction) et un bouton Décharger, ainsi que le modèle d'image (local ou cloud), la taille des images et le **Modèle annexe** |
| Fournisseurs | Serveurs sur cet ordinateur, clés d'API et connexions avec un abonnement |
| Recherche web | Automatique, Bing, Brave Search, DuckDuckGo, Ecosia, Mojeek, Yahoo ou Startpage |
| Statistiques | Coût, tokens et réponses dans le temps, part utilisée des limites de chaque abonnement, vitesse par modèle, budgets et prix modifiables. Les réponses locales sont facturées au tarif OpenRouter du modèle sur lequel elles reposent |
| Mémoire | **Utiliser la mémoire**, **Enregistrer de lui-même**, et ce que l'assistant retient de vous et de vos projets, que vous pouvez ajouter, modifier et supprimer |
| Données | Ce qui est stocké, et l'effacement de l'historique |
| Diagnostics | Le dossier des journaux, et Exporter les diagnostics pour un signalement de bug. L'export remplace votre dossier personnel et votre nom d'utilisateur |
| Extensions | Serveurs, serveurs distants, compétences et appareils associés |
| API locale | Une API compatible OpenAI sur cet ordinateur, désactivée par défaut |

![Les paramètres généraux de Draggy : langue, et l'interrupteur qui affiche la vitesse et la mémoire pendant qu'il répond.](shot:app-settings-general)

## Chat et Code

Chacun a ses **Préférences** : son modèle, son mode de réflexion, son accès au web et ses instructions personnalisées. Chat ajoute **Parler** et **Bibliothèque**. Code ajoute **Autorisations** et **Projets**, où chaque projet garde son mode de permission, son `AGENTS.md` ou `DRAGGY.md` et tout ce que vous avez toujours autorisé.

La page Bibliothèque indexe un dossier de documents par le sens, pour que les recherches dans Chat retrouvent les passages pertinents. L'indexation demande un modèle d'embedding. Draggy utilise celui que vous avez choisi, ou en choisit un adapté à votre carte graphique, et le télécharge la première fois que vous ajoutez un dossier. Quand un autre modèle prend le relais, les dossiers déjà ajoutés sont indexés à nouveau avec lui.

Les instructions personnalisées sont ajoutées à chaque conversation de ce côté.

Les Préférences de Code contiennent aussi **Sous-agents** et **Modèles des sous-agents**. [Sous-agents](doc:chat-and-code#subagents) explique les deux.

## Accès à distance

Ouvrez **Paramètres > Accès à distance**, cliquez sur **Associer un appareil**, puis scannez le code QR ou ouvrez le lien sur votre téléphone. **Tout révoquer** coupe l'accès à tous les appareils.

Les messages sont chiffrés de bout en bout et le relais ne voit que des données chiffrées. Draggy utilise `relay.draggy.org`, ou un relais que vous hébergez vous-même, à indiquer sous **Avancé**. N'importe quel appareil associé peut répondre à une autorisation en attente.

## L'API locale

Sur `127.0.0.1:11500`, en boucle locale uniquement, avec une clé Bearer obligatoire, et les requêtes portant un en-tête `Origin` sont refusées d'emblée pour qu'une page web ne puisse pas l'atteindre. Elle sert `/v1/models` et `/v1/chat/completions`.
