---
title: "Chat et Code"
description: "Deux côtés, chacun avec son historique, son modèle et ses réglages."
section: use
---

<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>X</kbd> (<kbd>⌘</kbd><kbd>Shift</kbd><kbd>X</kbd> sur macOS) passe de l'un à l'autre.

Rien de réglé d'un côté n'atteint l'autre. Code travaille dans un seul dossier et montre chaque changement sous forme de diff.

|  | Chat | Code |
| --- | --- | --- |
| Conversations | Historique, rangé en [projets](doc:chat-projects) si vous voulez | Sessions, une liste par projet |
| Fichiers | Ce qu'il a écrit pour vous | Le dossier du projet |
| Modèle | Le sien | Le sien, ou celui de Chat |
| Outils | Web, navigateur, documents | Fichiers, commandes, code, git, plans |
| Voix | Parler | Pas ici |

## La zone de saisie

| Contrôle | Ce qu'il fait |
| --- | --- |
| Désactivé / Faible / Moyen / Élevé / Maximum | Combien le modèle réfléchit. Désactivé coupe le raisonnement plutôt que d'en demander moins. |
| Activé / Désactivé | S'il peut chercher sur le web. |
| Nom du modèle | Le modèle qui répond. <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>I</kbd> (<kbd>⌘</kbd><kbd>Shift</kbd><kbd>I</kbd> sur macOS) ouvre le menu des modèles. **Ajouter aux favoris** liste un modèle sous **Favoris** dans ce menu. |
| Sans limites | Retire les règles de sécurité du prompt système de ce chat. Voir plus bas. |
| Roue de contexte | Le remplissage de la fenêtre. Cliquez pour le détail. |

Tapez `/` pour les commandes : `/new`, `/model`, `/compact`, `/settings`, `/web`, `/think`, `/voice`, `/files`, `/image`, ou toute [compétence](doc:glossary#skill) activée. `/permissions`, `/memory` et `/init` fonctionnent dans Code seulement.

Une image collée ou jointe s'affiche en carte dans le composeur, et vous pouvez la retirer avant d'envoyer.

**Sans limites** vous demande d'abord une confirmation, car les réponses peuvent alors être nuisibles, offensantes ou fausses. Cela retire les règles de sécurité du prompt système de ce chat seulement. Avec un modèle cloud, le modèle ou son fournisseur peut encore refuser. Avec un modèle local, Draggy cherche aussi sur Hugging Face une version sans refus, et propose de la télécharger. S'il n'y en a pas, **Créer** en fabrique une sur cet ordinateur avec Heretic : cela télécharge les poids complets du modèle et plusieurs Go d'outils Python, demande un GPU capable de contenir le modèle entier, et peut prendre une heure ou plus. **Changer le prompt seulement** passe ce téléchargement.

## Questions interactives

Quand le modèle a besoin que vous choisissiez ou précisiez quelque chose, il pose la question dans une carte du chat. Vous choisissez une réponse ou plusieurs, ou vous écrivez la vôtre. Une question en plusieurs parties a une barre pour passer à la partie suivante, valider ou sauter.

## Suivre les appels d'outils

Chaque appel d'outil apparaît pendant que le modèle l'écrit, avec son nom et ses arguments sous forme de lignes clé et valeur. L'écriture d'un long fichier défile dans une petite boîte qui suit la dernière ligne. Quand un appel se termine, une ligne discrète indique ce qu'il a donné, par exemple le nombre de résultats ou de lignes. Les appels d'outils en lecture seule s'exécutent en parallèle. À la fin de la réponse, le travail du tour se replie en une seule ligne de résumé, et un clic le rouvre. Les étapes restent dans le chat quand vous le rouvrez.

Un tour n'a pas de limite d'appels d'outils. Il continue jusqu'à ce que le modèle réponde ou que vous l'arrêtiez. Un [sous-agent](doc:glossary#subagent) s'arrête toujours après 75 requêtes au modèle, et un modèle sur [colibri](doc:glossary#colibri) après 6.

## Sous-agents {#subagents}

Le modèle peut confier une tâche autonome, comme une recherche large, à un sous-agent. Un sous-agent démarre avec un contexte vide et seulement les outils que le modèle lui donne. Il ne peut pas modifier de fichiers ni lancer de commandes sauf si le modèle le lui permet, et jamais en mode plan. Il renvoie un résumé, pas ses étapes. Chacun s'affiche en carte dans la réponse. **Arrêter le sous-agent** sur la carte arrête ce sous-agent seul, et la réponse continue sans lui. **Ouvrir la conversation** sur la carte montre ce que fait le sous-agent. Pendant son exécution, vous pouvez lui écrire un message depuis là, et il le lit après son étape en cours. Une fois terminé, sa conversation est en lecture seule.

`Paramètres → Code → Sous-agents` les désactive et fixe combien tournent en même temps et combien une réponse peut en lancer, sans limite par défaut. Celui qui peut modifier des fichiers tourne seul. Avec un modèle sur cet ordinateur, ils tournent un par un.

En dessous, **Modèles des sous-agents** a trois lignes, **Faible**, **Moyen** et **Fort**, chacune réglée sur un modèle d'un fournisseur. Le modèle choisit une ligne pour chaque sous-agent : une faible pour une simple recherche, une forte pour un raisonnement difficile. Une ligne laissée sur **Comme le modèle actif** fait tourner le modèle du chat. Draggy ne fait tourner qu'un de ses propres modèles à la fois, donc seuls les modèles des fournisseurs sont proposés.

## File d'attente des messages

Pendant qu'une réponse se génère, écrivez la suite et appuyez sur <kbd>Entrée</kbd> pour l'orienter : la note entre dans la réponse en cours. Appuyez sur <kbd>Ctrl</kbd>+<kbd>Entrée</kbd> pour la mettre en file d'attente pour le tour suivant, ou sur <kbd>Ctrl</kbd>+<kbd>Maj</kbd>+<kbd>Entrée</kbd> pour interrompre et envoyer maintenant. Sur macOS, appuyez sur <kbd>⌘</kbd> au lieu de <kbd>Ctrl</kbd>. Les messages en file d'attente sont enregistrés, donc ils survivent à un redémarrage. Une note de guidage peut être reprise avec **Reprendre pour modifier** avant le tour suivant, puis modifiée.

## Revenir à un message {#rewind}

**Revenir à ce message**, sur un message que vous avez envoyé, ramène la conversation et ses fichiers à ce message. Un aperçu liste les fichiers qui vont changer. **Revenir en arrière** l'applique.

Les modifications de fichiers faites après le message sont annulées, et sa réponse est effacée, comme si vous l'aviez arrêtée avant qu'elle ne réponde. L'ancienne réponse et tout ce qui suit restent derrière les flèches de version de cette réponse. Seules les modifications faites avec les outils de fichiers de l'agent sont annulées. Ce qu'une commande a fait, comme `npm install`, reste.

Un fichier modifié hors de la conversation depuis est marqué **Modifié hors de la conversation**, et le bouton devient **Écraser et revenir en arrière**, car le retour remplace votre modification. Si une modification ne peut plus être annulée, le retour est refusé et rien ne change. Le bouton est désactivé pendant qu'une réponse s'écrit.

Enregistrer la modification d'un message que vous avez envoyé revient aussi à ce message : les modifications de fichiers faites après lui sont annulées, puis le message modifié est envoyé. S'il y a des modifications à annuler, le même aperçu s'ouvre d'abord et rien ne change tant que vous ne l'avez pas confirmé. L'ancienne formulation et tout ce qui suit restent derrière les flèches de version du message. La modification est désactivée pendant qu'une réponse s'écrit.

**Ouvrir une conversation à partir d'ici** copie plutôt la conversation jusqu'à un message dans une nouvelle. Les modifications faites dans la conversation d'origine ne peuvent pas être annulées depuis la copie.

## Dessins et scènes 3D {#drawings}

Demandez un graphique, une carte, une mise en page ou une scène 3D, et le modèle peut les dessiner directement dans la discussion. Un dessin fonctionne à part du reste de Draggy et ne charge rien depuis le web.

Sur Linux et macOS, les boutons et les éléments animés d'un dessin fonctionnent. Sur Windows, ils sont désactivés pour l'instant : une scène 3D y reste immobile, et vous pouvez la tourner à la main.

## Exporter les discussions

**Exporter…** dans le menu de session de la barre latérale ouvre **Exporter la discussion**. Choisissez un **Format**, Markdown (`.md`), HTML (`.html`) ou PDF (`.pdf`), et si vous voulez **Inclure les appels d'outils** et **Inclure la réflexion**. Le fichier contient aussi les diffs de code et les mesures de génération.

**Fichier de session**, sous **Plus**, enregistre une archive avec tout ce qu'affiche la conversation : chaque message et ses versions précédentes, les résultats des outils, les pièces jointes et le contenu des fichiers que l'agent a lus ou modifiés. Elle laisse de côté les clés d'API, les réglages, les autorisations accordées et les copies gardées pour **Annuler**. Vérifiez l'archive avant de la partager, car elle contient ce que contenaient ces fichiers. **Ouvrir une discussion depuis un fichier de session (.draggy-session)**, un bouton en haut de la barre latérale, en ouvre une.

## Quand une conversation s'allonge {#long-conversations}

Quand une réponse atteint la limite de contexte et que le modèle a de la place, Draggy passe la fenêtre à la taille suivante et continue d'écrire. Quand l'espace libre tombe au quart de ce que le modèle peut retenir, ou à 50 000 tokens sur une grande fenêtre, Draggy replie la partie ancienne de la conversation en un résumé, et la conversation continue. Les instructions, les outils, la mémoire et les compétences comptent dans ce seuil. Pour les modèles cloud payants, il est plafonné à 64 000 tokens, sauf si vous fixez une limite. Si un fournisseur n'indique pas ce que son modèle peut retenir, Draggy replie la conversation à ce plafond, à votre limite, ou quand le fournisseur refuse un message trop long. Un serveur qui coupe la conversation sans le dire ne refuse jamais rien : fixez-lui une limite.

`/compact` le fait maintenant. `/compact-limit 20k` déplace le seuil, et `auto` le remet.
