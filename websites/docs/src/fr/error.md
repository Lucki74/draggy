---
title: "Messages d'erreur"
description: "Les messages d'erreur que Draggy peut afficher, ce que chacun signifie et quoi faire ensuite."
---

## Moteur local {#engine}

### Draggy n'a pas pu joindre son moteur de modèles {#engine-unreachable}

Le moteur s'est arrêté ou a été bloqué avant de pouvoir répondre.

#### Ce que cela signifie

Draggy a démarré le moteur, puis n'a pas pu s'y connecter. Le moteur s'est arrêté, le plus souvent parce qu'il a manqué de mémoire en cours de route, ou parce que quelque chose sur l'ordinateur a bloqué la connexion. Cette connexion ne quitte jamais votre machine.

#### Que faire

- Renvoyez le message. Draggy redémarre le moteur pour vous.
- Si cela se répète, le modèle est probablement trop gros pour la mémoire dont vous disposez. Voyez [pas assez de mémoire](doc:error#out-of-memory).
- Vérifiez qu'un pare-feu ou un antivirus ne bloque pas les connexions entre Draggy et `127.0.0.1`.

### Le moteur de modèles n'a pas pu être démarré {#engine-would-not-start}

Draggy n'a pas pu lancer le moteur et n'a donné aucune autre raison.

#### Ce que cela signifie

Draggy utilise un petit programme, le moteur, pour exécuter les modèles. Son lancement a échoué sans dire pourquoi. La cause habituelle est que le programme est absent, ou qu'il a été mis en quarantaine ou bloqué par un logiciel de sécurité.

#### Que faire

- Redémarrez Draggy et réessayez.
- Cherchez `llama-server` dans la quarantaine de votre logiciel de sécurité, et autorisez-le.
- Si le moteur a disparu, lancez un modèle local : Draggy télécharge d'abord le moteur depuis GitHub. Si ce téléchargement échoue, vérifiez que cet ordinateur peut joindre `github.com`, puis relancez le modèle.

### Le modèle a mis trop de temps à charger {#load-timeout}

Le moteur n'est pas devenu prêt dans le délai que Draggy accorde.

#### Ce que cela signifie

Draggy attend que le moteur finisse de charger un modèle, plus longtemps pour un fichier plus gros : entre 30 secondes et 3 minutes. Si le modèle n'est pas prêt à ce moment-là, Draggy abandonne plutôt que de vous laisser attendre.

La cause habituelle est un modèle proche de la taille de votre mémoire, ou plus grand, si bien que l'ordinateur passe son temps à échanger au lieu de charger. Un disque lent, ou un antivirus qui analyse un fichier tout juste téléchargé, produit le même effet.

#### Que faire

- Réessayez. Le second chargement est souvent bien plus rapide, car le fichier est désormais en cache.
- Choisissez un modèle plus petit, ou fermez d'abord les autres programmes gourmands.
- Si cela arrive avec tous les modèles, voyez [pas assez de mémoire](doc:error#out-of-memory).

### Le moteur s'est arrêté pendant le chargement du modèle {#engine-stopped-loading}

Le moteur a quitté pendant le chargement, et les mots après le code de sortie disent pourquoi.

#### Ce que cela signifie

Le moteur a démarré, puis s'est arrêté avant la fin du chargement du modèle. Le message se termine par le code de sortie et les dernières paroles du moteur, et c'est cette partie qui dit ce qui s'est passé.

#### Que faire

- Si les mots parlent de mémoire, voyez [pas assez de mémoire](doc:error#out-of-memory).
- S'ils parlent d'une architecture inconnue, voyez [le moteur ne prend pas encore ce modèle en charge](doc:error#unsupported-architecture).
- S'ils parlent du fichier, voyez [le fichier du modèle est endommagé](doc:error#damaged-model-file).
- Sinon, envoyez-nous ces mots avec votre journal ; la dernière section ci-dessous explique comment.

### Un autre modèle a été démarré en premier {#another-model-started}

Choisir un second modèle pendant le chargement du premier a abandonné le premier.

#### Ce que cela signifie

Draggy exécute un seul modèle à la fois. Si vous en choisissez un autre, ou envoyez un message avec un autre modèle sélectionné, pendant que le premier charge encore, le premier chargement est abandonné pour laisser le moteur à la requête la plus récente. Ce message concerne le chargement abandonné.

#### Que faire

- Rien n'est cassé. Attendez que le dernier modèle choisi ait fini de charger.
- Renvoyez le message quand c'est fait.

### Un autre programme utilise le port du moteur {#port-in-use}

Le moteur écoute sur un port local que quelque chose d'autre occupe.

#### Ce que cela signifie

Draggy parle à son moteur sur le port `11435` de votre propre ordinateur. Un autre programme occupe ce port, le moteur ne peut donc pas démarrer. C'est souvent une seconde copie de Draggy, ou un moteur resté actif après un plantage.

#### Que faire

- Fermez toute autre copie de Draggy, quittez Draggy complètement, puis rouvrez-le.
- Sous Windows, `netstat -ano | findstr :11435` indique quel processus occupe le port. Sous macOS et Linux, `lsof -i :11435` le fait.
- Redémarrer l'ordinateur élimine tout ce qui serait resté actif.

### Pas assez de mémoire pour faire tourner le modèle {#out-of-memory}

Le modèle et son contexte ne tiennent pas dans la mémoire disponible, et comment les y faire tenir.

#### Ce que cela signifie

Un modèle a besoin de place pour ses poids et pour le contexte qu'il traite, dans la mémoire de votre carte graphique ou, sans elle, dans la mémoire du système. Le moteur en a demandé plus qu'il n'y en avait de libre, et on le lui a refusé.

#### Que faire

- Choisissez un modèle plus petit, ou une quantification plus légère du même. Les tableaux du [documentation](doc:models) montrent ce qui tient sur quel matériel.
- Réduisez la **Fenêtre de contexte** dans `Paramètres → Modèles`.
- Fermez les programmes qui utilisent la carte graphique, comme les jeux, les logiciels de montage vidéo et les autres outils d'IA, puis réessayez.

### Le moteur ne prend pas encore ce modèle en charge {#unsupported-architecture}

Le modèle appartient à une famille que cette version du moteur ne sait pas exécuter.

#### Ce que cela signifie

Chaque modèle appartient à une famille, son architecture, et le moteur doit savoir comment exécuter cette famille. Un modèle sorti après la version du moteur qu'utilise Draggy peut être d'un genre que le moteur n'a jamais vu, et il refuse de le charger.

#### Que faire

- Mettez Draggy à jour. Le moteur est une version de llama.cpp, et la prise en charge d'une nouvelle famille arrive dans les versions plus récentes.
- Choisissez un modèle d'une famille que le moteur exécute déjà, comme ceux des tableaux de modèles de la documentation.

### Le moteur n'a pas pu lire un appel d'outil {#tool-call-unreadable}

Un appel d'outil de la conversation est mal formé, et comment passer outre.

#### Ce que cela signifie

Un modèle utilise un outil en écrivant un appel structuré : le nom de l'outil et ses arguments. Le moteur vérifie chaque appel de la conversation avant de répondre, et quand l'un d'eux est mal formé, par exemple sans type ou avec des arguments illisibles, il refuse toute la requête plutôt que de deviner.

L'appel fautif peut être celui que le modèle vient d'écrire, ou un appel déjà présent dans l'historique de la discussion : renvoyer le message échoue alors de la même façon.

#### Que faire

- Renvoyez le message. Un faux pas isolé ne se répète généralement pas.
- Commencez une nouvelle discussion si l'erreur persiste. Cela retire l'appel mal formé de l'historique.
- Prenez un modèle plus grand, ou désactivez quelques outils. En dessous d'environ 4 milliards de paramètres, l'appel d'outils est peu fiable et empire à mesure que des outils sont activés.

### Le moteur a signalé un problème que Draggy ne reconnaît pas {#unknown-engine-error}

Le moteur a dit quelque chose que Draggy ne sait pas encore expliquer.

#### Ce que cela signifie

Le moteur a signalé un problème pour lequel Draggy n'a pas encore d'explication en mots simples. Le message reprend les propres mots du moteur après *a signalé un problème*, pour que rien ne vous soit caché.

#### Que faire

- Renvoyez le message, et commencez une nouvelle discussion si cela se répète.
- Essayez un autre modèle. Si le problème suit un modèle en particulier, c'est ce modèle.
- Cherchez les mots du moteur, et signalez-les-nous ci-dessous. Chacun dont nous entendons parler peut être expliqué ici.

### Pas assez de mémoire pour le moteur colibri {#colibri-out-of-memory}

Le modèle demande plus de mémoire que l'ordinateur n'en a de libre, et comment en libérer.

#### Ce que cela signifie

colibri est le moteur de Draggy pour les grands modèles Mixture-of-Experts qui ne tiennent pas en mémoire. Il lit des parties du modèle depuis votre disque, ce qui le rend lent. Cet ordinateur n'a pas assez de mémoire libre pour le modèle choisi, le moteur a donc refusé de le charger.

#### Que faire

- Fermez les autres programmes, surtout ceux qui utilisent beaucoup de mémoire, puis réessayez.
- Réduisez la **Fenêtre de contexte** dans `Paramètres → Modèles`.
- Choisissez un modèle plus petit. Les tableaux du [documentation](doc:models) montrent ce qui tient sur quel matériel.

### Cette version de colibri ne peut pas exécuter le modèle {#colibri-unsupported-model}

Le modèle choisi demande une version de colibri plus récente ou différente de celle installée.

#### Ce que cela signifie

colibri est le moteur de Draggy pour les grands modèles Mixture-of-Experts. Chaque version ne peut exécuter que certains modèles. Le modèle que vous avez choisi demande une version plus récente ou différente de celle qui est installée, le moteur a donc refusé de le charger.

#### Que faire

- Choisissez un autre modèle dans `Paramètres → Modèles`.

### Windows a bloqué le moteur colibri {#colibri-blocked-by-windows}

Les réglages de sécurité de Windows ont empêché le moteur de démarrer, et comment l'autoriser.

#### Ce que cela signifie

colibri est le moteur de Draggy pour les grands modèles Mixture-of-Experts. Windows a refusé de le démarrer. Le contrôle intelligent des applications est peut-être activé : il bloque les programmes qu'il ne reconnaît pas. Draggy ne modifie pas ce réglage, le moteur reste donc bloqué tant que Windows ne l'autorise pas.

#### Que faire

- Ouvrez Sécurité Windows et cherchez un élément bloqué qui mentionne colibri. Autorisez-le s'il y est.
- Le contrôle intelligent des applications est un réglage de Windows. Vérifiez-le dans Sécurité Windows si vous voulez changer sa façon de traiter les nouveaux programmes.
- Redémarrez Draggy et réessayez.

### Pas assez de mémoire pour le modèle d'image {#image-out-of-memory}

Le modèle d'image demande plus de mémoire que l'ordinateur n'en a de libre, et comment la libérer.

#### Ce que cela signifie

Un modèle d'image a besoin de sa propre mémoire pour dessiner. Le modèle de discussion, ou d'autres programmes, peuvent en occuper la plus grande partie. Draggy vérifie ce qu'il faut avant de charger le modèle d'image, et s'arrête s'il n'y a pas assez de mémoire libre.

#### Que faire

- Déchargez le modèle de discussion, ou fermez les programmes qui utilisent la carte graphique, puis réessayez.
- Choisissez un modèle d'image plus petit.
- Redémarrez l'ordinateur pour libérer la mémoire utilisée par les programmes précédents.

### Le moteur d'image n'a pas démarré {#image-engine-would-not-start}

Draggy n'a pas pu lancer le moteur d'image, ou celui-ci s'est arrêté pendant le chargement ou le dessin.

#### Ce que cela signifie

Le moteur d'image est un programme distinct du moteur de discussion. Draggy n'a pas pu le lancer, ou il s'est arrêté pendant le chargement ou le dessin. Quand la cause est connue, le message la précise.

#### Que faire

- Réessayez. Redémarrez Draggy si l'échec se répète.
- Si le message nomme une bibliothèque comme `libgomp.so.1` sous Linux, installez-la et redémarrez Draggy. Le paquet s'appelle `libgomp1` sous Debian et Ubuntu, et `libgomp` sous Fedora.
- Si le message dit qu'il manque une bibliothèque sans la nommer, réinstallez le moteur d'image dans `Paramètres → Modèles`.
- Vérifiez qu'un logiciel de sécurité n'a pas mis le moteur en quarantaine. Autorisez-le, puis réessayez.

### Ce processeur ne peut pas exécuter le moteur d'image {#image-engine-unsupported-cpu}

Le processeur n'a pas une instruction dont le moteur d'image a besoin, il ne peut donc pas fonctionner ici.

#### Ce que cela signifie

Le moteur d'image utilise une instruction que ce processeur ne possède pas. Il ne peut pas fonctionner sur cet ordinateur, quels que soient les réglages.

#### Que faire

- La génération d'images demande un ordinateur avec un processeur plus récent.
- La discussion par texte n'est pas touchée, car le moteur d'image est séparé du moteur de discussion.

## Fichiers de modèle {#models}

### Un fichier dont le modèle a besoin n'a pas pu être ouvert {#missing-model-file}

Une partie du modèle manque dans le dossier des modèles.

#### Ce que cela signifie

Le modèle, ou un fichier dont il dépend, n'est pas là où Draggy l'attend. Il a pu être déplacé ou supprimé à la main, ou retiré par un outil de nettoyage ou un antivirus.

#### Que faire

- Supprimez le modèle dans `Paramètres → Modèles` et téléchargez-le à nouveau, pour que chaque fichier nécessaire soit remis en place.
- Ne sortez pas de fichiers du dossier des modèles. Draggy les retrouve par leur nom et leur emplacement.

### Une partie d'un modèle fractionné est manquante {#model-parts-missing}

Un modèle stocké en plusieurs fichiers a besoin de chacun d'eux.

#### Ce que cela signifie

Les très gros modèles sont stockés en plusieurs fichiers, nommés par exemple `model-00001-of-00004.gguf`. Le moteur ouvre lui-même les autres parties et ne peut pas démarrer si l'une manque dans le dossier. Draggy les vérifie avant de démarrer, et c'est ce qu'il a trouvé manquant.

#### Que faire

- Supprimez le modèle dans `Paramètres → Modèles` et téléchargez-le à nouveau pour obtenir toutes les parties. Un téléchargement inachevé laisse les dernières parties absentes.
- Si vous avez copié les fichiers à la main, copiez toutes les parties, pas seulement la première.

### Le fichier du modèle est endommagé ou incomplet {#damaged-model-file}

Le fichier ne peut pas être lu comme un modèle, souvent parce qu'un téléchargement a été interrompu.

#### Ce que cela signifie

Le moteur lit un fichier de modèle depuis son premier octet, et il a trouvé quelque chose qui n'est pas un modèle valide, ou un fichier qui s'arrête trop tôt. Le plus souvent, un téléchargement a été interrompu, le disque s'est rempli, ou le fichier n'est pas du tout un modèle `.gguf`.

#### Que faire

- Supprimez le modèle dans `Paramètres → Modèles`, puis téléchargez-le à nouveau.
- Vérifiez que le disque a la place nécessaire. Le téléchargement demande la taille complète du modèle.
- Pour le moteur llama, seuls les fichiers `.gguf` fonctionnent. Les autres formats doivent d'abord être convertis.

### Le modèle est encore en cours de chargement {#model-still-loading}

Le moteur lit le modèle en mémoire et ne peut pas encore répondre.

#### Ce que cela signifie

Un modèle doit être lu depuis le disque jusqu'en mémoire avant de pouvoir répondre, et un gros modèle prend du temps. Tant que ce n'est pas fini, le moteur répond qu'il charge. Rien n'est cassé.

#### Que faire

- Patientez un instant, puis renvoyez le message.
- Si cela ne se termine jamais, voyez [le modèle a mis trop de temps à charger](doc:error#load-timeout).

### Ce modèle ne peut pas lire les images {#image-not-supported}

Pourquoi une image jointe est refusée, et comment obtenir un modèle qui sait la lire.

#### Ce que cela signifie

Un modèle ne peut regarder une image que s'il a un second fichier à côté de lui, appelé projecteur d'image. Draggy télécharge ce fichier avec le modèle quand le dépôt en propose un, et démarre le modèle avec. Quand le moteur n'arrive pas à charger le projecteur, Draggy démarre le modèle sans lui pour que la discussion par texte continue de fonctionner. Le modèle ne peut alors plus recevoir d'images, et en envoyer une est refusé avec ce message.

#### Pourquoi le projecteur peut ne pas se charger

Le moteur comprend un ensemble fixe de types de projecteurs. Un projecteur d'un type qu'il ne connaît pas est refusé. Quelques modèles en fournissent un que seule une version modifiée de llama.cpp sait lire, et l'indiquent sur leur propre page. Draggy utilise la version standard de llama.cpp : ces modèles servent donc pour le texte, mais pas pour les images.

#### Que faire

- Renvoyez le message sans l'image. Le modèle fonctionne toujours pour le texte.
- Choisissez un autre modèle de vision dans la liste de `Paramètres → Modèles`.
- Redémarrer Draggy, ou télécharger à nouveau le modèle, lui fait réessayer le projecteur. C'est utile après une mise à jour de Draggy.

### La conversation est trop longue pour le modèle {#context-too-long}

Le message ne tient plus dans la fenêtre de contexte du modèle, et comment lui faire de la place.

#### Ce que cela signifie

Chaque modèle a une fenêtre de contexte : la quantité de texte qu'il peut garder en tête à la fois. Vos messages, ses réponses, les résultats des outils et les fichiers joints comptent tous. Cette requête est plus grande que la fenêtre avec laquelle le moteur a été démarré, il l'a donc refusée.

#### Que faire

- Commencez une nouvelle discussion. L'ancienne reste dans votre historique.
- Baissez la limite de compactage dans `Paramètres → Modèles` pour que Draggy résume plus tôt les anciens messages.
- Augmentez la **Fenêtre de contexte** au même endroit. Une fenêtre plus grande demande plus de mémoire : un modèle qui tenait à l'aise peut cesser de tenir. Voyez alors [pas assez de mémoire](doc:error#out-of-memory).
- Joignez moins de choses à la fois. Un long fichier ou un gros collage peut à lui seul remplir une petite fenêtre.

### colibri n'a pas pu lire le modèle sur le disque {#colibri-disk-read}

Le moteur n'a pas pu lire les fichiers du modèle sur le disque, et quoi vérifier.

#### Ce que cela signifie

colibri est le moteur de Draggy pour les grands modèles Mixture-of-Experts. Il lit des parties du modèle depuis le disque qui contient le dossier des modèles, pendant son fonctionnement. La lecture a échoué en cours de route, le moteur n'a donc pas pu charger le modèle. Le disque est peut-être débranché ou peu fiable, ou un autre programme retient le fichier.

#### Que faire

- Vérifiez que le disque qui contient le dossier des modèles est connecté, puis réessayez.
- Fermez les programmes qui pourraient analyser ou verrouiller le fichier du modèle, puis réessayez.
- Si cela échoue encore, supprimez le modèle dans `Paramètres → Modèles` et téléchargez-le à nouveau.

### Les fichiers du modèle ne sont pas dans un format que colibri lit {#colibri-model-format}

Les fichiers du modèle choisi ne correspondent pas à un format que colibri sait charger, et comment obtenir une copie qui fonctionne.

#### Ce que cela signifie

colibri est le moteur de Draggy pour les grands modèles Mixture-of-Experts, et il lit un seul format de modèle précis. Les fichiers du modèle choisi sont endommagés, incomplets, ou dans un autre format, le moteur n'a donc pas pu les ouvrir comme un modèle.

#### Que faire

- Supprimez le modèle dans `Paramètres → Modèles`, puis téléchargez-le à nouveau.
- Vérifiez que le téléchargement est allé jusqu'au bout. Un téléchargement interrompu peut laisser des fichiers qui ne s'ouvrent pas.
- Si vous avez copié les fichiers à la main, remplacez-les par un téléchargement neuf.

### Le modèle d'image ne correspond pas à sa somme de contrôle {#image-model-damaged}

Le modèle d'image téléchargé n'a pas passé la vérification de sa somme de contrôle, Draggy l'a donc supprimé.

#### Ce que cela signifie

Draggy vérifie chaque modèle d'image téléchargé avec une somme de contrôle. Celui-ci ne correspond pas : le fichier est incomplet ou a été modifié, et Draggy l'a supprimé.

#### Que faire

- Téléchargez à nouveau le modèle d'image dans `Paramètres → Modèles`.
- Vérifiez qu'il reste de la place sur le disque. Un disque plein peut interrompre un téléchargement.
- Si l'échec se répète, réessayez plus tard avec une connexion stable.

## Fournisseurs {#providers}

### Le fournisseur est injoignable {#provider-unreachable}

Pourquoi Draggy n'a reçu aucune réponse, ou seulement une partie, d'un fournisseur cloud ou d'un serveur local, et quoi vérifier.

#### Ce que cela veut dire

Draggy a envoyé le message au fournisseur et n'a rien reçu en retour : pas de connexion, un nom introuvable, ou un serveur qui n'écoutait pas. Pour un fournisseur cloud, c'est le plus souvent le réseau. Pour un serveur local comme Ollama ou LM Studio, c'est le plus souvent le serveur qui n'est pas lancé.

La connexion peut aussi être coupée pendant l'écriture de la réponse. Le texte déjà reçu reste dans le chat, et la réponse indique que la connexion a échoué.

#### Que faire

- Vérifiez que cet ordinateur est en ligne, puis renvoyez le message.
- Pour un serveur local, lancez-le, puis appuyez sur **Rechercher** dans `Paramètres → Fournisseurs`.
- Pour un serveur personnalisé, vérifiez son **Adresse** sous **Avancé** dans la ligne du fournisseur.
- Un VPN, un proxy ou un pare-feu peut bloquer un fournisseur et pas les autres. Essayez sans.

### Le fournisseur n'a rien envoyé pendant longtemps {#provider-silent}

Pourquoi Draggy a cessé d'attendre une réponse, et que faire.

#### Ce que cela veut dire

La connexion au fournisseur était ouverte, mais rien n'arrivait. Draggy attend dix minutes pour un fournisseur cloud et une heure pour un serveur à une adresse à vous, comme Ollama ou LM Studio. Au moindre signe de vie, l'attente repart de zéro : un modèle qui réfléchit longtemps n'est donc pas coupé tant que son fournisseur donne des nouvelles. Le texte déjà reçu reste dans le chat.

#### Que faire

- Renvoyez le message. Si cela se reproduit, le fournisseur a peut-être un problème : essayez un autre modèle.
- Pour un serveur à vous, cherchez une erreur dans sa fenêtre ou son journal, et relancez-le s'il est bloqué.
- Une longue conversation prend plus de temps à lire sur un ordinateur lent. Un nouveau chat ou un modèle plus petit répond plus vite.

### Le fournisseur n'a pas accepté la clé d'API {#provider-invalid-key}

Pourquoi un fournisseur refuse la clé envoyée par Draggy, et comment en mettre une qui marche.

#### Ce que cela veut dire

Le fournisseur a répondu, mais a refusé la clé. Elle a pu être mal copiée, révoquée, ou créée pour un autre fournisseur ou un autre projet chez le même.

#### Que faire

- Créez une nouvelle clé sur le site du fournisseur et copiez-la en entier.
- Dans `Paramètres → Fournisseurs`, ouvrez le fournisseur, collez la nouvelle clé dans **Clé d'API**, puis appuyez sur **Tester**.
- Si le test affiche des modèles, la clé marche. Renvoyez le message.

### Le compte du fournisseur n'a plus de crédit {#provider-no-credit}

Pourquoi un fournisseur cesse de répondre quand le compte n'a plus de crédit ni de quota, et que faire.

#### Ce que cela veut dire

La clé est valide, mais le compte derrière n'a plus de crédit, plus de quota, ou pas de moyen de paiement. Les clés d'API sont facturées par le fournisseur à l'usage, à part de tout abonnement chez lui.

#### Que faire

- Ouvrez la page de facturation sur le site du fournisseur et ajoutez du crédit ou un moyen de paiement.
- Si vous payez ChatGPT ou Claude, connectez-vous avec cette offre plutôt qu'avec une clé, dans `Paramètres → Fournisseurs`.
- Ou choisissez un modèle sur cet ordinateur dans le menu des modèles. Il ne coûte rien.

### Le fournisseur limite les requêtes {#provider-rate-limited}

Pourquoi un fournisseur demande à Draggy de ralentir, et combien de temps attendre.

#### Ce que cela veut dire

Le fournisseur plafonne le nombre de requêtes ou la quantité de texte qu'un compte peut envoyer par minute. Draggy a déjà attendu et réessayé. Le plafond était toujours atteint, alors il s'est arrêté au lieu d'insister.

#### Que faire

- Attendez une minute, puis renvoyez le message.
- Une longue tâche dans Code envoie beaucoup de requêtes. Un palier supérieur sur le site du fournisseur relève le plafond.
- Ou passez pour l'instant à un autre fournisseur ou à un modèle sur cet ordinateur.

### Le fournisseur ne propose pas ce modèle {#provider-model-not-found}

Pourquoi un fournisseur ne reconnaît plus un modèle, et comment en choisir un autre.

#### Ce que cela veut dire

Le fournisseur n'a pas reconnu le nom du modèle. Les fournisseurs retirent et renomment leurs modèles, et certains ne sont ouverts qu'à certains comptes.

#### Que faire

- Choisissez un autre modèle dans le menu des modèles.
- Dans `Paramètres → Fournisseurs`, ouvrez le fournisseur et appuyez sur **Tester** pour récupérer sa liste actuelle.
- Décochez-y le modèle pour qu'il n'apparaisse plus dans les menus.

### Le modèle ne peut pas utiliser d'outils {#provider-tools-unsupported}

Pourquoi un serveur refuse une demande qui propose des outils, et où désactiver les outils pour un modèle.

#### Ce que cela veut dire

Draggy a envoyé ses outils au modèle, comme la recherche web et l'exécution de commandes, et le serveur les a refusés. Certains modèles n'ont jamais appris à appeler des outils, et certains serveurs demandent d'activer l'appel d'outils, comme vLLM avec `--enable-auto-tool-choice` ou llama.cpp avec `--jinja`.

#### Que faire

- Si le serveur sait appeler des outils, activez cette option et renvoyez le message.
- Sinon, ouvrez `Paramètres → Fournisseurs`, ouvrez le fournisseur et désactivez **Outils** à côté du modèle. Code fonctionne alors en **Plan seulement** avec ce modèle.
- Ou choisissez un modèle qui sait utiliser des outils.
- Si le message dit que le modèle n'accepte pas les outils avec un niveau de réflexion, réglez la réflexion sur **Désactivé** ou **Auto**.

### La conversation est trop longue pour ce modèle {#provider-context-too-long}

Pourquoi un fournisseur refuse une conversation au-delà de la limite du modèle, et comment continuer.

#### Ce que cela veut dire

Chaque modèle lit une quantité fixe de texte à la fois. La conversation, avec ses fichiers et les résultats des outils, a dépassé ce que ce modèle accepte.

#### Que faire

- Commencez une nouvelle discussion. Un court résumé de la précédente suffit souvent pour continuer.
- Joignez seulement les fichiers dont parle la question.
- Ou choisissez un modèle avec un contexte plus grand dans le menu des modèles.

### Le fournisseur a refusé la requête {#provider-refused}

Pourquoi un fournisseur refuse de répondre, et ce qui change la réponse.

#### Ce que cela veut dire

Les contrôles de sécurité du fournisseur ont arrêté la requête. Chaque fournisseur fixe ses propres règles, parfois plus strictes que le modèle seul. Draggy ne filtre rien ici.

#### Que faire

- Reformulez la demande, ou précisez à quoi elle sert.
- Essayez un autre fournisseur, ou un modèle sur cet ordinateur.

### Le fournisseur n'est pas disponible dans votre région {#provider-region-unavailable}

Pourquoi un fournisseur refuse de servir certains pays, et ce qui reste utilisable.

#### Ce que cela veut dire

Le fournisseur ne sert pas le pays ou la région d'où semble venir votre connexion. C'est sa décision, et Draggy n'a aucun moyen de la contourner.

#### Que faire

- Utilisez un autre fournisseur qui sert votre région.
- Ou utilisez un modèle sur cet ordinateur. Il n'a besoin d'aucun fournisseur.

### Le fournisseur a signalé un problème {#provider-unknown-error}

Que faire quand un fournisseur échoue d'une façon que Draggy ne reconnaît pas.

#### Ce que cela veut dire

Le fournisseur a renvoyé une erreur pour laquelle Draggy n'a pas d'article. Le message montre ses propres mots après son nom, et ils disent souvent ce qui ne va pas.

#### Que faire

- Lisez les mots du fournisseur dans le message, et renvoyez le message.
- Consultez la page d'état du fournisseur. Une panne de son côté se règle d'elle-même.
- Si cela continue, ouvrez un ticket sur GitHub avec ces mots, sans votre clé.

## Comptes de connexion {#accounts}

### Le compte est déconnecté {#account-signed-out}

Pourquoi une connexion ChatGPT ou Claude cesse de marcher, et comment se reconnecter.

#### Ce que cela veut dire

Draggy passe par l'outil de chaque entreprise pour les offres ChatGPT et Claude, connecté avec votre compte. Cette connexion a pris fin : elle a expiré, a été révoquée depuis la page de sécurité du compte, ou le mot de passe a changé.

#### Que faire

- Dans `Paramètres → Fournisseurs`, sous Comptes, reconnectez-vous.
- Le navigateur ouvre la page de connexion de l'entreprise. Draggy n'a pas de champ de mot de passe pour ces comptes.

### Le quota de l'offre est épuisé pour l'instant {#account-limit-reached}

Pourquoi une offre ChatGPT ou Claude cesse de répondre un moment, et quand elle revient.

#### Ce que cela veut dire

Une offre donne droit à un quota par période, fixé par l'entreprise. Il est épuisé. Quand l'entreprise indique l'heure de remise à zéro, le message la donne.

#### Que faire

- Attendez la remise à zéro, puis renvoyez le message.
- Pour ChatGPT, la ligne dans `Paramètres → Fournisseurs` montre la part utilisée de chaque période.
- En attendant, choisissez un autre modèle dans le menu : un autre fournisseur, ou un modèle sur cet ordinateur.

### L'outil du compte n'a pas pu démarrer {#account-runtime-unavailable}

Pourquoi l'outil qui donne accès à une offre ChatGPT ou Claude n'a pas démarré, et comment le relancer.

#### Ce que cela veut dire

Chaque offre passe par l'outil de l'entreprise : Codex pour ChatGPT et Claude Code pour Claude. Draggy le télécharge une fois, à la première connexion. Cette fois, l'outil manquait, le téléchargement a échoué, ou il s'est arrêté plusieurs fois de suite.

#### Que faire

- Vérifiez que cet ordinateur est en ligne, attendez un instant, puis renvoyez le message.
- Déconnectez-vous puis reconnectez-vous dans `Paramètres → Fournisseurs`. La connexion récupère l'outil s'il manque.
- Un logiciel de sécurité peut bloquer un programme tout juste téléchargé. Autorisez-le, puis réessayez.

## Toujours bloqué {#still-stuck}

`Paramètres → Diagnostics → Ouvrir le dossier des journaux` contient les journaux. Pour un rapport de bogue, `Paramètres → Diagnostics → Exporter les diagnostics` enregistre une archive zip qui les contient. Elle remplace votre dossier personnel et votre nom d'utilisateur, mais relisez-la avant de la partager. [Ouvrez un ticket](https://github.com/Lucki74/draggy/issues/new?template=bug_report.yml) avec le message que vous avez vu et ce fichier, ou lisez [Dépannage](doc:troubleshooting).
