---
title: "Navigateur"
description: "Chercher sur le web, lire des pages et piloter une vraie fenêtre de navigateur."
section: use
---

## Le web et le navigateur

`search_web` lance une requête ; `read_url` récupère une page et en extrait le texte. Les deux n'acceptent que `http` et `https` sur l'internet public, donc on ne peut pas les diriger vers un fichier local. L'outil de navigateur refuse aussi les adresses privées, y compris les noms publics qui pointent vers votre réseau local. <kbd>Ctrl</kbd>+<kbd>Maj</kbd>+<kbd>B</kbd> ouvre le panneau du navigateur.

Le panneau du navigateur s'ouvre sous Windows, macOS et Linux : vous pouvez naviguer à côté d'une conversation sur les trois. Il utilise WebView2 sous Windows, WKWebView sous macOS et WebKitGTK sous Linux. Sous Windows, son bloqueur de publicités utilise les listes de filtres d'uBlock Origin, EasyList et AdGuard sur le moteur adblock-rust, et vous pouvez désactiver le blocage dans le panneau.

Pour les sites où il faut cliquer, l'agent pilote le panneau avec ses outils de navigation interactifs, et le panneau s'ouvre pour afficher chaque page qu'il visite. Pour l'instant, ces outils ne fonctionnent que sous Windows. Sous macOS et Linux, l'agent utilise `search_web` et `read_url`, qui fonctionnent sur les trois systèmes.

![Une page de test de bloqueur de publicités ouverte dans la fenêtre de navigation de Draggy, avec son score de protection affiché.](shot:app-browser)

Une page derrière un contrôle Cloudflare ou un captcha est signalée comme demandant une personne. Passez-le vous-même dans le navigateur et le modèle pourra lire le site ensuite, parce que vous partagez la même session.
