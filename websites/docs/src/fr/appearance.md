---
title: "Apparence"
description: "Thème, couleur d'accent et taille du texte."
section: customize
---

## Thème

`Paramètres → Apparence` propose le clair, le sombre et 16 thèmes de couleur : neuf sombres et sept clairs. Activez « Comme le système » pour suivre le réglage clair ou sombre de votre ordinateur. Le dessin en haut de la page montre votre choix tout de suite.

![Les paramètres Apparence de Draggy : un dessin de l'application, « Comme le système », la couleur d'accent, la taille du texte et les thèmes sombres.](shot:app-settings-appearance)

## Packs de thème

Un pack de thème est un petit fichier JSON qui contient des couleurs et, si vous voulez, une police et un fond d'écran. Importez-le depuis un fichier ou en le collant dans `Paramètres → Apparence`, puis appuyez sur Appliquer. Appuyez de nouveau sur le même bouton pour le désactiver. Choisir un thème ou une couleur d'accent le désactive aussi. L'export enregistre le pack actif, ou à défaut le thème et la couleur d'accent choisis.

```json
{
  "format": "draggy-theme-pack",
  "version": 1,
  "name": "Deep water",
  "mode": "dark",
  "colors": { "canvas": "#0a192f", "base": "#112240", "raised": "#1d3557", "text": "#e6f1ff", "accent": "#64ffda" },
  "fontFamily": "Inter, sans-serif"
}
```

`mode` vaut `light` ou `dark`. `accent` et `fontFamily` sont facultatifs, et la police doit être installée sur votre ordinateur pour s'afficher. `wallpaper` est facultatif lui aussi : une image PNG, JPEG ou WebP écrite en adresse `data:` en base64, de 450 Ko au plus. Draggy ne charge rien depuis le Web pour un pack et vous prévient quand le texte serait difficile à lire.

## Couleur d'accent

L'accent colore les boutons, la barre de progression, les interrupteurs, les liens, la sélection et les contours de focus. Il y en a sept : vermillon (par défaut), bleu, orange, vert, rose, bleu ciel et jaune.

## Taille du texte

La même page règle la taille du texte, de 7 à 16 pixels, 13 par défaut. Elle s'applique à tout le texte de l'application, pas seulement aux chats, et le reste du texte garde ses proportions : le texte des chats est un peu plus grand que celui des menus. <kbd>Ctrl</kbd>+<kbd>+</kbd> et <kbd>Ctrl</kbd>+<kbd>-</kbd> (<kbd>Cmd</kbd> sur Mac) zooment en plus toute la fenêtre.
