---
title: "Outils et capacités"
description: "Recherche, navigateur, documents, fichiers et exécution de code."
section: control
---

## Créer des fichiers

Word depuis du Markdown, PowerPoint avec un titre par diapositive, Excel depuis du CSV ou du HTML, et des PDF mis en page par le moteur du navigateur. Joignez-les en retour et Draggy les lit. Un PDF scanné n'a pas de texte à extraire, et Draggy le dit.

Les compétences Word, Excel, PowerPoint et PDF sont toujours actives et ne se désactivent pas. Le modèle charge la bonne avant d'écrire le fichier.

Les types de fichiers exécutables et de scripts sont refusés lors de la création d'un document ou à l'ouverture d'un fichier. Les scripts et installateurs s'ouvrent dans leur dossier au lieu de s'exécuter.

## Exécuter du code

L'agent exécute les commandes et scripts dans le dossier du projet via le volet de terminal. Sous Windows, sous Linux et sur les Mac Apple silicon, ils s'exécutent dans un [bac à sable](doc:permissions#sandbox). Chaque commande suit le mode d'autorisation actif. Une commande longue passe en tâche d'arrière-plan, que le modèle peut lire, attendre ou arrêter. Les commandes peuvent aussi tourner dans un conteneur Docker ou sur un hôte SSH ; [le bac à sable](doc:permissions#sandbox) explique comment.

Après une modification, l'agent demande à son serveur de langage les erreurs, et corrige celles qu'il trouve. Draggy trouve les serveurs dans votre `PATH`, et **Serveurs de langage** dans les réglages de Code les liste ; installez-en un pour l'activer. **Signaler les avertissements** envoie aussi les avertissements à l'agent.

La carte du dépôt connaît les symboles du projet et ce qui les appelle, et l'agent peut s'en servir pour chercher dans le code.

## Worktrees

**Nouvelle tâche dans un worktree** donne à une tâche son propre worktree git et sa branche, donc elle travaille à part de votre copie. Quand la tâche se termine, une carte propose **Squash et fusionner**, **Avance rapide** ou **Abandonner**.

## GitHub

L'extension **GitHub** demande un jeton d'accès personnel. Avec lui, l'agent peut aussi ouvrir des pull requests et lire les commentaires de revue, les issues et les journaux de CI, et la carte d'une pull request a un bouton **Corriger la CI**.

## Le dossier du chat

Chaque conversation de Chat a son propre dossier. Les fichiers que le modèle crée y sont enregistrés, et ses commandes s'y exécutent, dans le [bac à sable](doc:permissions#sandbox) et sans réseau une fois celui-ci en place. Le bac à sable a Python 3 : les scripts y tournent sans rien installer. **Ouvrir le dossier du chat** l'ouvre dans votre gestionnaire de fichiers, le volet Fichiers liste son contenu, et un fichier s'ouvre dans un onglet d'aperçu modifiable. Le dossier est supprimé avec le chat.

## Vos propres documents

Indiquez un dossier dans `Paramètres → Documents` et son contenu est indexé sur votre machine, puis cherché par le sens. Un [projet dans Chat](doc:chat-projects) peut avoir ses propres fichiers.

**Documents**, dans les réglages d'un projet, ajoute des dossiers que seules les discussions de ce projet consultent. Le chat et les autres projets ne les voient jamais, et les réponses citent les sources utilisées. Les embeddings tournent par défaut sur le moteur de Draggy, ou passent par une API compatible OpenAI, et l'index peut vivre dans Qdrant ou Chroma.

## Désactiver des outils

Un outil qui n'est pas disponible à l'instant n'apparaît pas dans la liste que voit le modèle. La recherche web est coupée quand vous la mettez sur **Désactivé**, et les outils web partent avec elle.
