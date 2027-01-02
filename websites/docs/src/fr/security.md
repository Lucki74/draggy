---
title: "Sécurité"
description: "Ce que Draggy peut faire, ce qu'il refuse et comment signaler un problème."
section: fix
---

Cette page rassemble au même endroit les limites et les contrôles de Draggy. Chaque section renvoie à la page qui la traite en entier. Certaines requêtes partent sans que vous les demandiez, comme les vérifications de mise à jour.

## Modes d'autorisation

Chaque appel d'outil passe par une même vérification avant de s'exécuter. Le mode choisi détermine ce qui demande une confirmation en premier.

- **Plan seulement** lit le projet et propose des changements. Il ne modifie rien et n'exécute aucune commande.
- **Demander d'abord** demande avant chaque modification de vos fichiers et avant chaque commande qui n'est pas en lecture seule.
- **Intelligent**, le mode par défaut des nouveaux projets, modifie les fichiers sans demander. Il demande avant les suppressions et les commandes qui ne sont pas en lecture seule. Une fois son modèle de risque téléchargé, les commandes jugées peu risquées s'exécutent sans demander.
- **Turbo** modifie, supprime et déplace des fichiers dans le dossier du projet et exécute des commandes dans un bac à sable, sans demander. Il demande avant tout ce qui sort du dossier.
- **YOLO** modifie, supprime et exécute des commandes sur tout l'ordinateur, sans demander et sans bac à sable.

La lecture ne demande jamais, dans aucun mode. Le tableau complet est sur la page [Autorisations](doc:permissions).

## Dossiers et fichiers refusés

Draggy les refuse quel que soit le mode.

- Les dossiers comme `.ssh`, `.aws`, `.gnupg`, `.kube`, `.docker`, `.password-store`
- Les fichiers comme `.env`, `id_rsa`, `.pem`, `.pfx`, `.key`, `.npmrc`, `.netrc`, `.git-credentials`, `credentials`
- Toute lecture de plus de 2 Mo

C'est ce que refusent les outils de fichiers. Une commande qui nomme un de ces fichiers ou dossiers vous demande d'abord, sauf en **YOLO** ou si vous avez déjà autorisé cette commande. Les présentations Keynote se terminent aussi par `.key` et sont donc traitées de la même façon.

Les types de fichiers exécutables et de scripts sont refusés lors de la création d'un document ou à l'ouverture d'un fichier. Les scripts et installateurs s'ouvrent dans leur dossier au lieu de s'exécuter. **Ouvrir** n'accepte que les fichiers du projet du chat ou des dossiers de Draggy ; un dossier, ou un fichier sans extension marqué comme exécutable, est lui aussi montré dans son dossier. Des exemples sont sur la page [Projets](doc:projects#ce-qui-reste-refusé), et [Outils et capacités](doc:tools#créer-des-fichiers) couvre les documents.

## Exécuter du code

Sous Windows, sous Linux et sur les Mac Apple silicon, les commandes s'exécutent dans un bac à sable qui ne voit que le dossier du projet. Le dossier est accessible en écriture dans tous les modes, et le bac à sable n'a pas de réseau, sauf si **Réseau dans le bac à sable** est activé, et alors seulement par le proxy de Draggy. Aucune de vos variables d'environnement n'y parvient. En **YOLO**, et partout où il n'y a pas de bac à sable, les commandes s'exécutent directement sur votre machine, avec votre compte utilisateur. Une sortie de plus de 30 000 caractères est tronquée au milieu. Les pages [Commandes](doc:commands#limites) et [Permissions](doc:permissions) détaillent les limites et les règles d'approbation.

## Serveurs distants et ce qu'ils atteignent

Un serveur MCP est un programme qui donne à Draggy des outils supplémentaires. Un serveur local est installé avec npm dans son propre dossier et tourne directement sur votre ordinateur, sous votre compte, avec les identifiants que vous avez saisis. Les scripts d'installation sont refusés et aucun shell n'est impliqué. Aucun serveur n'est activé par défaut.

Un serveur distant tourne ailleurs et est joint en HTTPS. Les serveurs distants se connectent en OAuth avec PKCE. Un serveur local envoie aussi des requêtes au service avec lequel il travaille, comme GitHub. La page [Confidentialité et données](doc:privacy#ce-qui-atteint-le-réseau) indique où part chaque type de requête, et [Extensions et compétences](doc:extensions#le-catalogue) couvre les serveurs.

## Journaux et diagnostics

**`app.log`** contient les événements, avec les requêtes et les réponses réduites à des empreintes et des longueurs, et les secrets masqués. `debug.log` enregistre la sortie en continu par sa longueur, pas par son texte.

Pour un signalement de bug, utilisez `Paramètres → Diagnostics → Exporter les diagnostics`. Il remplace votre dossier personnel et votre nom d'utilisateur, mais relisez le fichier avant de le partager. Les étapes sont sous [Toujours bloqué](doc:troubleshooting#toujours-bloqué).

## Téléchargements

Téléchargez Draggy uniquement depuis ce site ou depuis la page des versions GitHub. La version Windows n'est pas signée avec un certificat d'éditeur. Chaque version contient un fichier `SHA256SUMS.txt`, et Draggy vérifie chaque mise à jour qu'il télécharge. Le premier lancement est expliqué sur la page [Installation](doc:installation).

## Signaler une vulnérabilité

Utilisez le formulaire de signalement privé de GitHub, plutôt qu'un ticket public. Dites ce que vous avez fait, ce qui s'est passé et ce que vous attendiez. Une preuve de concept, même brouillonne, est bienvenue. Indiquez le numéro de build de Draggy, et votre système d'exploitation si cela compte.

[Signaler une vulnérabilité sur GitHub](https://github.com/Lucki74/draggy/security/advisories/new). La politique complète est dans [SECURITY.md](https://github.com/Lucki74/draggy/blob/main/SECURITY.md).
