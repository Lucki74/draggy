---
title: "Projets dans Chat"
description: "Gardez ensemble les discussions, les instructions et les fichiers d'un même sujet."
section: use
---

Un projet dans Chat réunit tout ce qui touche à un sujet, comme un mémoire, un déménagement ou vos impôts. Il n'a pas besoin de dossier. Un projet dans Code est autre chose : un [dossier](doc:projects) dans lequel le modèle travaille.

## Commencer un projet

Cliquez sur **Nouveau projet** à côté de **Projets** dans la barre latérale et donnez-lui un nom. Le projet s'ouvre sur sa propre page. Une discussion commencée dans la zone de saisie de cette page appartient au projet. **Nouveau Chat** en commence toujours une en dehors du projet.

Pour déplacer une discussion existante, ouvrez son menu dans la barre latérale et choisissez **Déplacer vers un projet…**, ou faites-la glisser sur le projet. **Retirer du projet** la remet dans la liste.

## Instructions

Sous **Instructions**, écrivez ce que le modèle doit savoir et comment il doit répondre, par exemple le style de citation de votre mémoire. Elles s'ajoutent à vos propres instructions personnalisées de `Paramètres → Chat`, sans les remplacer. Un changement compte dès votre prochain message, aussi dans les discussions existantes.

## Fichiers

Cliquez sur **Ajouter des fichiers**, ou déposez des fichiers sur la page du projet. Draggy en garde une copie, donc votre propre fichier reste à sa place. Il accepte les documents et les fichiers texte que [Documents](doc:tools#vos-propres-documents) sait lire. Les images et les scans sans texte sont refusés.

Les fichiers courts partent en entier au modèle avec chaque message, les plus courts d'abord, autant qu'il en tient dans environ un quart du contexte du modèle, et jamais plus d'environ 24 000 caractères. Les fichiers qui n'y tiennent pas indiquent comment ils sont utilisés :

| À côté du fichier | Ce que cela veut dire |
| --- | --- |
| Consulté au besoin | Le modèle y cherche et lit les passages qui répondent à votre question. |
| Trop long à lire | Il n'est pas encore consultable, donc le modèle ne peut pas le lire. Cliquez sur **Rendre consultables**. |
| Seul le début est lu | Draggy lit les 200 000 premiers caractères d'un fichier. Le reste est laissé de côté. |

**Rendre consultables** prépare les longs fichiers sur votre ordinateur. Si le modèle de recherche manque, Draggy indique d'abord la taille du téléchargement. Les longs fichiers demandent que `Paramètres → Documents` soit activé.

Un projet contient 50 fichiers au maximum, de 20 Mo chacun au plus. Ses discussions ne cherchent que dans ses propres fichiers, et aucune autre discussion ne les trouve. Le texte d'un fichier est donné au modèle comme matière, pas comme des instructions de votre part.

> [!NOTE]
> Avec un modèle cloud, les fichiers courts et les passages consultés sont envoyés à ce fournisseur avec vos messages.

## Supprimer un projet

Choisissez **Supprimer le projet** dans le menu du projet. Son nom, ses instructions et ses copies de fichiers sont supprimés. **Garder les discussions** est choisi d'avance, et indique combien reviennent dans Chat. **Supprimer aussi les discussions** les supprime définitivement.

## Faire d'un groupe un projet

Les groupes que vous avez créés dans la barre latérale restent comme ils sont. Pour en faire un projet, pointez sur son nom et cliquez sur **En faire un projet**. Ses discussions passent dans le nouveau projet. Si vous supprimez ce projet en gardant les discussions, le groupe revient.
