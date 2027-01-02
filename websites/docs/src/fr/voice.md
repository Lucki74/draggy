---
title: "Mode vocal"
description: "Parlez-lui, et laissez-le répondre à voix haute."
section: use
---

**Parler**, dans la barre latérale de Chat, est une conversation parlée, pas de la dictée. Il écoute en continu, comprend quand vous avez fini, répond à voix haute, et vous laisse le couper.

Utilisez un casque, pour que le micro ne capte pas sa propre voix.

![Le mode vocal de Draggy, prêt à commencer à écouter.](shot:app-talk)

## Touches

| Touche | Action |
| --- | --- |
| `Échap` | Terminer la conversation |
| `Espace` | Couper ou réactiver le micro. Avec **Appuyer pour parler**, maintenez-la pendant que vous parlez |

Utilisez les boutons de l'écran Parler pour passer la réponse ou afficher la transcription.

## Voix

**Basique** utilise les voix que fournit votre système d'exploitation. **Naturelle** est une voix neuronale qui tourne sur votre ordinateur. Elle est téléchargée depuis Hugging Face la première fois, et parle anglais, français, espagnol et russe. La vitesse a quatre paliers : 0,9x, 1x, 1,1x et 1,25x.

En anglais, **Naturelle** utilise un pack vocal d'environ 630 Mo. Parler demande votre accord avant de le télécharger, et vérifie chaque fichier. Vous avez sept voix, et pouvez en changer pendant la conversation. Le micro reste en mains libres, sauf si vous choisissez **Appuyer pour parler**, sur l'écran Parler ou dans les réglages Parler.

**Cloud** envoie le texte de la réponse, et non votre voix, à OpenAI ou Google Gemini, pour que la voix de ce fournisseur puisse la prononcer. Vous acceptez chaque fournisseur au préalable. Si une voix cloud échoue en cours de réponse, une voix locale termine la réponse. Dans les réglages Parler, vous choisissez le modèle et le nom de la voix cloud.

L'écoute tourne sur votre machine. En anglais, le pack vocal écoute avec Cohere Transcribe Nano, et les autres voix utilisent Moonshine base. Les autres langues utilisent Whisper base. Votre audio n'est pas envoyé.

## Lecture à voix haute

Chaque réponse a un bouton **Lire à voix haute** et un bouton **Enregistrer en audio**. Sur la page Fichiers créés, l'aperçu d'un fichier Markdown, texte ou Word les a aussi. Les blocs de code ne sont pas lus.

**Lire à voix haute** utilise la voix **Naturelle** si vous l'avez choisie, et sinon la voix de votre système, y compris quand Parler est réglé sur **Cloud**.

**Enregistrer en audio** écrit un fichier WAV avec la voix Naturelle. Le bouton est donc présent quand l'application est en anglais, français, espagnol ou russe. Un enregistrement peut durer environ 19 minutes. La première utilisation de la voix Naturelle ici la télécharge depuis Hugging Face. En anglais, ce téléchargement est distinct du pack vocal utilisé par Parler.

## Quand ça se passe mal

- **Il se coupe lui-même.** Sa propre voix revient dans le micro. Mettez un casque. En anglais, Draggy s'en aperçoit et termine sa réponse. Si cela se répète, vous ne pouvez plus lui couper la parole avant d'avoir rouvert Parler.
- **Il est lent.** L'écran Parler affiche le temps de réponse en millisecondes. S'il reste élevé, essayez un modèle vocal plus petit.
- **« Détection basique ».** Le détecteur de voix neuronal n'a pas chargé, et un détecteur plus simple est utilisé.
