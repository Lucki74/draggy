---
title: "Questions fréquentes"
description: "Réponses courtes sur le coût, la confidentialité, le matériel et les mises à jour."
section: fix
---

## Draggy est-il gratuit ?

Oui. Il ne coûte rien et n'a pas de formule payante. Un fournisseur que vous ajoutez vous facture selon ses propres conditions.

## Faut-il une connexion internet ?

Oui, pour certaines choses : télécharger les modèles et les modèles vocaux, la recherche web, la vérification des mises à jour, les listes de filtres du bloqueur de publicités, et tout fournisseur, voix cloud ou modèle d'image cloud que vous ajoutez. Par défaut, le chat, Code, la recherche dans vos documents et la voix tournent sur votre ordinateur.

## Faut-il une carte graphique ?

Non. Draggy choisit un modèle que votre matériel peut faire tourner. Une carte graphique dédiée le rend généralement plus rapide. [Choisir un modèle](doc:models) présente les modèles pour chaque taille de carte graphique.

## Puis-je l'utiliser avec ChatGPT, Claude ou Gemini ?

Oui. Connectez-vous avec un abonnement ChatGPT ou Claude, ou ajoutez une clé API pour Google Gemini ou un autre fournisseur, dans Paramètres, Fournisseurs. Le moteur intégré reste le choix par défaut.

## Qu'est-ce qui quitte mon ordinateur ?

Draggy envoie des requêtes quand vous les lancez, comme les téléchargements de modèles et les recherches web. Il en envoie aussi seul, comme les vérifications de mises à jour et les listes du bloqueur de publicités. Vos conversations ne quittent votre ordinateur que si vous ajoutez un fournisseur cloud. La [politique de confidentialité](site:privacy-policy) nomme les services concernés.

## Puis-je utiliser les modèles que j'ai déjà ?

Oui, avec les serveurs locaux. Lancez-en un, puis appuyez sur Rechercher dans Paramètres, Fournisseurs. Draggy trouve les serveurs comme Ollama et LM Studio qui tournent sur cet ordinateur.

## Demande-t-il avant de modifier des choses ?

En mode par défaut, Intelligent, les modifications ordinaires de fichiers passent sans demander, mais déplacer et supprimer des fichiers demandent d'abord. Les commandes en lecture seule s'exécutent d'elles-mêmes dans un bac à sable sous Windows, sous Linux et sur les Mac Apple silicon, et toute autre commande demande d'abord, sauf si le modèle de risque, à télécharger à part, la juge peu risquée. Demander d'abord demande aussi avant chaque modification. Turbo avance dans le dossier du projet et demande avant tout ce qui en sort. YOLO ne demande rien et n'a pas de bac à sable. Plan seulement ne modifie rien. Les modifications faites par le modèle peuvent être annulées ; une commande, elle, ne peut pas l'être, et les fichiers supprimés vont dans la corbeille.

## Pourquoi mon ordinateur m'avertit-il à l'ouverture ?

Les versions de Draggy ne sont pas encore signées avec un certificat d'éditeur, donc Windows et macOS affichent un avertissement au premier lancement. Les étapes pour passer outre sont sur la [page de téléchargement](site:download#first-run).

## Se met-il à jour tout seul ?

Oui. Draggy se met à jour lui-même sous Windows, macOS et Linux, à partir d'un flux signé. Il vérifie au lancement, puis toutes les six heures. Une mise à jour trouvée au lancement s'installe dans la fenêtre de démarrage, sauf si vous choisissez **Démarrer sans mettre à jour**. Une mise à jour trouvée plus tard attend dans Réglages, Général, sous Mises à jour, et **Mettre à jour vers la dernière version** apparaît dans la barre de titre. Rien ne se télécharge avant que vous choisissiez **Installer et redémarrer**. Désactivez **Mise à jour automatique au démarrage** sur cette page si vous voulez que Draggy n'installe rien au lancement.

## Quelles langues parle-t-il ?

Les écrans de l'application sont en anglais, français, espagnol et russe. La voix naturelle parle anglais, français et espagnol.

## Faut-il un compte ?

Non. Draggy n'a ni compte ni connexion à lui. Un fournisseur que vous ajoutez peut demander sa propre clé ou sa propre connexion.
