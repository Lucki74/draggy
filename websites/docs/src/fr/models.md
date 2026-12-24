---
title: "Choisir un modèle"
description: "Quel modèle convient à votre carte graphique."
section: start
---

[Les modèles d'embedding](doc:glossary#embedding-model) sont listés aussi. Ils transforment le texte en vecteurs pour la bibliothèque, et ils ne peuvent pas tenir une conversation.

## Parcourir et télécharger

`Paramètres → Modèles` liste les 100 modèles GGUF les plus tendance sur Hugging Face, avec une recherche. Cliquez sur un modèle pour déplier ses variantes de quantification. Chacune indique la taille de son fichier.

Cliquez sur le bouton de téléchargement d'une variante. Deux téléchargements tournent à la fois et les autres attendent dans une file, vous pouvez donc en aligner autant que vous voulez. L'icône de téléchargement à droite de la barre de recherche indique dans une pastille rouge combien sont en cours. Cliquez dessus pour voir chacun avec sa progression, son temps restant et un bouton d'annulation. Annuler un téléchargement en cours supprime aussitôt le fichier `.download` partiel, et annuler un téléchargement en attente le retire simplement de la file.

Chaque modèle installé porte des étiquettes : **Chat**, **Code**, **Embedding** ou **Images**. Les modèles d'embedding et d'images ne sont jamais proposés comme modèle de chat. Un modèle que l'app ne sait pas encore exécuter, comme la reconnaissance vocale ou la synthèse vocale, n'apparaît pas dans la liste de téléchargement.

Draggy détecte si un modèle prend en charge les outils et la réflexion. S'il ne les trouve pas dans un modèle qui les a, activez quand même la commande dans la zone de message et répondez **Oui**. Draggy s'en souvient pour ce modèle. Un modèle qui ne les a vraiment pas peut mal répondre ou renvoyer une erreur.

## Chargement en mémoire

Draggy charge un modèle uniquement quand vous envoyez une invite. La ligne d'état nomme l'étape en cours : démarrage du moteur, chargement du modèle, lecture de l'invite. Quand un modèle doit être rechargé, elle dit pourquoi, par exemple pour un contexte plus grand. Le pourcentage et le temps restant n'apparaissent que si le moteur indique où il en est.

![Les paramètres Modèles de Draggy avec trois téléchargements en cours : deux actifs avec le temps restant et une barre de progression, un en file d'attente, et une pastille rouge indiquant 3 sur l'icône de téléchargement.](shot:app-settings-downloads)

## Windows et Linux

Draggy choisit le meilleur modèle qui tient dans la mémoire vidéo et la RAM réunies et qui répond encore à une vitesse utilisable. Il laisse une partie de chacune libre : 2 Go ou plus de la carte sous Windows, 1 Go ou plus sous Linux, et au moins 3,5 Go ou un cinquième de la RAM, selon le plus grand des deux. Le contexte et la partie du modèle qui lit les images comptent aussi.

Les poids qui ne tiennent pas sur la carte sont lus en RAM, ce qui est plusieurs fois plus lent. Un modèle dense les lit tous pour chaque jeton. Un modèle à mélange d'experts (MoE) ne lit que ses experts actifs, donc il peut rester en grande partie en RAM. Draggy estime la vitesse d'après l'emplacement des poids et écarte un modèle dense qu'il place sous 12 jetons par seconde, ou un MoE sous 8.

Voici les choix sous Windows. Linux garde moins de mémoire libre sur la carte et obtient donc parfois la taille au-dessus. Moins de 2 Go de mémoire vidéo compte comme un graphisme intégré, qui utilise la RAM. Avec moins de 8 Go de RAM et sans carte, le choix est LFM3 1.7B.

| Mémoire vidéo | 8 Go de RAM | 16 Go de RAM | 32 Go de RAM | 64 Go de RAM |
| --- | --- | --- | --- | --- |
| Aucune ou intégrée | Qwen 3.5 4B | MiniCPM 5 15B | Qwen 4 35B | Qwen 4 35B |
| 6 Go | Nemotron 3.5 Bolt E4B | MiniCPM 5 15B | Qwen 4 35B | NemoChonk Nano 95B |
| 8 Go | MiniCPM 5 15B | MiniCPM 5 15B | Qwen 4 35B | NemoChonk Nano 95B |
| 12 Go | MiniCPM 5 15B | Qwen 4 35B, IQ4 | Qwen 4 35B | NemoChonk Nano 95B |
| 16 Go | MiniCPM 5 15B | Qwen 4 35B | Qwen 4 35B | NemoChonk Nano 95B |
| 24 Go | Muse Glimmer 1.5 30B | Muse Glimmer 1.5 30B | Muse Glimmer 1.5 30B | Muse Glimmer 1.5 30B |

Chaque choix garde au moins 4 bits par poids, car les fichiers plus petits perdent le fil dans les longues conversations. IQ4 est un fichier 4 bits plus compact et Q6 a 6 bits ; sans indication, c'est Q4. Le téléchargement peut dépasser la mémoire nécessaire : environ un tiers d'un fichier Qwen 4 35B est une table de recherche qui reste sur le disque.

La configuration affiche la taille du téléchargement et propose aussi un modèle plus léger, au plus deux fois plus petit. Les deux demandent 1,5 fois leur taille d'espace libre sur le disque.

## Apple silicon

Un Mac n'a pas de mémoire vidéo séparée. Draggy utilise 67 % de la mémoire unifiée jusqu'à 36 Go et 75 % au-delà, la compte une seule fois et laisse le reste au système. Une puce Pro, Max ou Ultra a plus de bande passante mémoire, donc elle peut faire tourner un modèle dense qui répondrait lentement sur une puce de base.

| Mémoire unifiée | Base | Pro | Max ou Ultra |
| --- | --- | --- | --- |
| À partir de 8 Go | Qwen 3.5 4B, Q6 | Qwen 3.5 4B, Q6 | Qwen 3.5 4B, Q6 |
| À partir de 16 Go | MiniCPM 5 15B | MiniCPM 5 15B | MiniCPM 5 15B |
| À partir de 32 Go | Qwen 4 35B, IQ4 | Qwen 4 35B, IQ4 | Muse Glimmer 1.5 30B |
| À partir de 36 Go | Qwen 4 35B | Qwen 4 35B | Muse Glimmer 1.5 30B |
| À partir de 96 Go | NemoChonk Nano 95B | NemoChonk Nano 95B | Muse Glimmer 1.5 30B |
| À partir de 512 Go | NemoChonk Nano 95B | DeepSeek V4.1 Flash | DeepSeek V4.1 Flash |

Sur macOS, Draggy prend en charge Apple silicon uniquement. Les Mac à processeur Intel ne sont pas pris en charge.

## Lire le chiffre GPU

`Paramètres → Modèles` montre, en pourcentage, quelle part de chaque modèle tient sur le GPU. Le vert veut dire que 98 % du modèle ou plus tient. L'orange, de 60 % à 98 %, fonctionne avec une partie sur le processeur, et c'est plus lent. Le rouge, en dessous de 60 %, est une taille trop grande : descendez d'une taille.

Un modèle chargé y gagne un bouton **Décharger**, qui libère la mémoire vidéo sans rien supprimer.

Le bouton corbeille supprime un modèle, même celui qu'un rôle utilise. Ce rôle se rabat alors sur un modèle restant.

## Le modèle annexe {#side-model}

**Modèle annexe**, dans `Paramètres → Modèles`, fait tourner les résumés, les titres et les sous-agents rapides sur un second moteur, à côté du modèle principal. Draggy le place sur le GPU ou le CPU selon la place, et prévient quand il n'y en a pas. **Désactivé** laisse ce travail au modèle principal.

## Le modèle vocal

Le [mode vocal](doc:voice) répond avec le modèle du chat. Pour lui en donner un autre, choisissez-le dans `Paramètres → Chat → [Parler](doc:glossary#talk)`.
