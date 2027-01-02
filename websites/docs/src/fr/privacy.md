---
title: "Confidentialité et données"
description: "Ce qui quitte la machine, ce qui est conservé, et où."
section: fix
---

Draggy n'a pas de compte et n'envoie aucune télémétrie. Les requêtes qu'il fait, comme les vérifications de mise à jour et les téléchargements de modèles, atteignent les hôtes listés ci-dessous. Sauf si vous ajoutez un fournisseur cloud, le modèle qui vous répond est un processus sur votre propre ordinateur, joint via `127.0.0.1`.

## Ce qui atteint le réseau

| Quoi | Où |
| --- | --- |
| Téléchargement de modèles | Hugging Face (huggingface.co). Les moteurs viennent de GitHub |
| Recherches web | Le fournisseur que vous choisissez. En automatique, plusieurs sont interrogés à la fois. |
| Pages lues ou ouvertes | Le site concerné |
| Icônes des résultats | Le site de chaque résultat, pas un service de favicons |
| Images dans les réponses | Le site de l'image, après votre clic. Les images de upload.wikimedia.org, commons.wikimedia.org, images.pexels.com, cdn.pixabay.com et live.staticflickr.com se chargent tout de suite, sans en-tête Referer |
| Listes du bloqueur de publicités | GitHub (listes uBlock Origin, EasyList et AdGuard) et oisd.nl (OISD), en arrière-plan lorsque le blocage est activé |
| Prix affichés pour les coûts et taux de change | GitHub (liste de prix LiteLLM), OpenRouter (liste des modèles) et api.frankfurter.dev. Requêtes GET uniquement, sans données de chat |
| Modèles vocaux | Hugging Face, au premier usage, ou pendant la configuration si Voix est cochée |
| Vérification et téléchargement des mises à jour | Les versions sur GitHub |
| Vérification de connexion à la première configuration | Hugging Face, une requête, quand aucun modèle n'est installé |
| Extensions activées | npm, puis le service concerné |
| Un fournisseur cloud que vous ajoutez | Ce fournisseur |
| Un modèle d'image cloud que vous choisissez | Ce fournisseur |
| Une voix cloud que vous acceptez | Ce fournisseur, le texte de la réponse de l'assistant seulement |
| La connexion avec ChatGPT ou Claude | OpenAI ou Anthropic, par l'outil ou le protocole de ce fournisseur |
| Claude Code, au démarrage d'une connexion Claude | L'API d'Anthropic, une requête de démarrage |
| L'utilisation d'un forfait Claude ou ChatGPT connecté | Anthropic ou OpenAI, par l'outil de ce fournisseur, quand le forfait est affiché |
| Les icônes des modèles dans Utilisation et coûts | Hugging Face, l'avatar de l'organisation d'un modèle local quand aucune icône de famille ne correspond, gardé sur le disque pour chaque organisation |
| La liste des fournisseurs | draggy.org, au plus une fois par jour, une fois un fournisseur cloud activé |
| L'agent browser sur macOS et Linux | Google (storage.googleapis.com), le téléchargement de Chrome for Testing, après votre accord |
| Les outils GitHub | api.github.com pour les pull requests, issues et CI |
| Approbations intelligentes | Hugging Face pour le modèle de risque, et GitHub pour ONNX Runtime, après votre accord |
| Sans limites | GitHub (uv et llama.cpp), PyPI et Hugging Face, quand vous créez un modèle sur votre ordinateur |
| Commandes dans Docker | Docker Hub, l'image Debian, après votre accord |
| Accès à distance | relay.draggy.org, ou le relais que vous indiquez, tant que l'accès à distance est activé et qu'une association est en cours ou qu'un appareil est associé. Il transmet des messages chiffrés qu'il ne peut pas lire |

Le tableau liste les requêtes faites par Draggy. Le blocage des publicités reste actif tant que vous ne le désactivez pas dans le volet du navigateur. Draggy fait aussi une vérification de connexion à la première configuration, quand aucun modèle n'est installé. Pour envoyer moins de requêtes, mettez la recherche web sur **Désactivé**, laissez les extensions éteintes, n'ajoutez aucun fournisseur cloud, voix cloud ni modèle d'image cloud. La vérification des mises à jour n'a aucun interrupteur. Les téléchargements de modèles et les modèles vocaux utilisés pour la première fois ont toujours besoin du réseau.

## Où tout est gardé

| Système | Dossier |
| --- | --- |
| Windows | `%APPDATA%\Draggy` |
| macOS | `~/Library/Application Support/Draggy` |
| Linux | `$XDG_DATA_HOME/Draggy`, ou `~/.local/share/Draggy` si cette variable n'est pas définie |

Dedans : `draggy.db` pour les conversations et les paramètres, `library.db` pour l'index des documents, `secrets.bin` pour les clés des fournisseurs et les identifiants d'extensions chiffrés (avec la clé dans `secrets.key` sur macOS et dans le trousseau du système sur Linux), les dossiers de connexion ChatGPT et Claude, et des dossiers pour les fichiers créés, les dossiers de chat (`chats`), les copies des fichiers des projets de Chat (`project-files`), les exécutions de code, les modèles vocaux et les serveurs installés.

Les données des versions de l'ère Electron sont transférées dans ce dossier au premier lancement, y compris l'ancien dossier `localai`. Copiez le dossier pour sauvegarder ou changer de machine, Draggy fermé. Supprimez-le pour repartir de zéro. Les identifiants de `secrets.bin` sont liés à cette machine et à ce compte : il faudra les ressaisir ailleurs.

## La clé sous Linux {#the-key-on-linux}

La clé qui ouvre `secrets.bin` se trouve dans le trousseau du bureau, comme GNOME Keyring, KWallet ou KeePassXC, et `secrets.key` ne fait que nommer l'entrée. Une copie du dossier de données, une sauvegarde par exemple, n'ouvre alors aucune de vos clés enregistrées. Les programmes lancés sous votre compte peuvent toujours la demander au trousseau.

Draggy y déplace la clé de lui-même, dès que le trousseau est déverrouillé. D'ici là, la clé est dans `secrets.key`, et les sauvegardes antérieures la contiennent encore.

Désactivez **Utiliser le trousseau du système** dans **Paramètres > Données** pour réécrire la clé dans `secrets.key`. Faites-le avant de réinitialiser le trousseau ou de revenir à une version plus ancienne de Draggy, qui ne sait pas lire la clé dans le trousseau.

Si votre ordinateur ouvre votre session tout seul, le trousseau reste en général verrouillé après chaque démarrage, et Draggy ne peut pas utiliser vos clés enregistrées tant que vous ne l'avez pas déverrouillé. Pour l'éviter, déverrouillez-le une fois, puis désactivez l'option.

`draggy acp` ne demande jamais de déverrouiller le trousseau. Dans une session sans bureau, par exemple en SSH, il ne peut pas lire les clés déplacées, sauf si le trousseau y est déjà ouvert.

Si le trousseau est définitivement perdu, les clés enregistrées le sont aussi. Fermez Draggy et supprimez `secrets.key`. Draggy crée alors une nouvelle clé, garde l'ancien `secrets.bin` sous un autre nom, et vous saisissez à nouveau vos clés.

## Désinstaller

> [!NOTE]
> Retirer l'application laisse ce dossier en place, pour qu'une réinstallation retrouve vos conversations. Supprimez le dossier pour retirer tout ce que Draggy garde, y compris les dossiers de connexion ChatGPT et Claude.
