---
title: "Navigateur"
description: "Chercher sur le web, lire des pages et piloter une vraie fenêtre de navigateur."
section: use
---

## Le web et le navigateur

`search_web` lance une requête ; `read_url` récupère une page et en extrait le texte. Les deux n'acceptent que `http` et `https` sur l'internet public, donc on ne peut pas les diriger vers un fichier local. L'outil de navigateur refuse aussi les adresses privées, y compris les noms publics qui pointent vers votre réseau local. <kbd>Ctrl</kbd>+<kbd>Maj</kbd>+<kbd>B</kbd> ouvre le panneau du navigateur.

Le panneau du navigateur s'ouvre sous Windows, macOS et Linux : vous pouvez naviguer à côté d'une conversation sur les trois. Il utilise WebView2 sous Windows, WKWebView sous macOS et WebKitGTK sous Linux. Son bloqueur de publicités utilise les listes de filtres d'uBlock Origin, EasyList et AdGuard, et vous pouvez désactiver le blocage dans le panneau. Sous Windows, le moteur adblock-rust examine chaque requête. Sous macOS et Linux, les listes deviennent des règles de contenu WebKit, qui couvrent moins de types de filtres et peuvent demander un moment de préparation la première fois.

Le panneau a des onglets. **Nouvel onglet** en ouvre un, et **Ouvrir dans le navigateur du système** envoie la page à votre navigateur habituel.

Pour les sites où il faut cliquer, l'agent pilote un navigateur avec ses outils interactifs, et le panneau affiche chaque page qu'il visite dans son propre onglet **Agent**. Une barre sur cet onglet indique ce que fait l'agent, avec **Mettre en pause**, **Reprendre**, **Arrêter** et **Reprendre la main**. Quand une page demande une connexion, une vérification ou un champ sensible, l'onglet est marqué **Action requise** et l'agent attend que vous interveniez.

Sous Windows, l'agent pilote le panneau lui-même. Sous macOS et Linux, il pilote Chrome for Testing, une copie de Chrome séparée de votre propre Chrome, de ses cookies et de son historique. Draggy la propose pendant la configuration, dans un onglet **Configuration de l'agent** du panneau, et sous **Navigateur de l'agent** dans `Paramètres → Chat → Préférences`, et ne télécharge rien tant que vous n'avez pas accepté. Le téléchargement est vérifié contre un SHA-256 épinglé dans Draggy. Le navigateur démarre à la première étape de navigation de l'agent et se ferme quand vous fermez le panneau Navigateur, environ cinq minutes après sa dernière étape, ou quand vous le supprimez dans les paramètres. Draggy ne lance jamais Chrome sans son bac à sable. Là où ce bac à sable ne peut pas démarrer, par exemple dans un conteneur, le navigateur de l'agent n'est pas proposé, et l'agent lit les pages avec `search_web` et `read_url`.

![Une page de test de bloqueur de publicités ouverte dans la fenêtre de navigation de Draggy, avec son score de protection affiché.](shot:app-browser)

Une page derrière un contrôle Cloudflare ou un captcha est signalée comme demandant une personne. Passez-le vous-même dans le navigateur et le modèle pourra lire le site ensuite, parce que vous partagez la même session.
