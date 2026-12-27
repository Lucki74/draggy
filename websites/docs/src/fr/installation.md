---
title: "Installation"
description: "Ce qu'il vous faut, l'avertissement du premier lancement, et comment arrivent les mises à jour."
section: start
---

## Ce qu'il vous faut

Un ordinateur capable d'exécuter des modèles de langage [quantifiés](doc:glossary#quantization). Une carte graphique est facultative. Elle rend en général les réponses plus rapides.

- Windows 10 ou 11 (64 bits), macOS 14 Sonoma ou plus récent (Apple silicon uniquement), ou Linux 64 bits avec WebKitGTK 4.1, comme Ubuntu 24.04 ou Fedora 40.
- Mémoire : au moins 4 Go (LFM3 1.7B). Recommandé : 16 Go (MiniCPM 5 15B) ou 32 Go (Qwen 4 35B).
- Espace disque libre égal à 1,5 fois la taille du modèle : environ 1,7 Go pour le plus petit modèle, 14 Go pour MiniCPM 5 15B et 54 Go pour Qwen 4 35B.
- Carte graphique : facultative. Recommandé : 8 Go de mémoire vidéo avec au moins 16 Go de mémoire système.

## Installer

Téléchargez le programme d'installation ou le paquet pour votre système d'exploitation sur [la page de téléchargement](site:download) ou sur [la page des versions GitHub](https://github.com/Lucki74/draggy/releases/latest) :

> [!PLATFORMS]
> - Windows: Lancez `draggy_3.0.N_setup.exe`. Il s'installe uniquement pour votre compte utilisateur, dans `%LOCALAPPDATA%\Programs\Draggy`. SmartScreen peut bloquer le programme d'installation, car la build n'est pas encore signée avec un certificat d'éditeur. Sélectionnez Informations complémentaires, puis Exécuter quand même. Lors d'une première installation, si WSL manque, le programme d'installation l'installe aussi pour le [bac à sable](doc:permissions#sandbox) des commandes : Windows demande les droits administrateur, et le bac à sable fonctionne après un redémarrage.
> - macOS: Téléchargez le `.zip` pour les Mac Apple silicon. Décompressez-le et placez Draggy dans Applications. L'application est signée ad hoc et non notarisée : au premier lancement, passez par Réglages système → Confidentialité et sécurité → Ouvrir quand même. Vous pouvez aussi lancer `xattr -dr com.apple.quarantine /Applications/Draggy.app` dans le Terminal.
> - Linux: Installez le .deb avec `sudo apt install ./fichier.deb`, ou le .rpm avec `sudo dnf install ./fichier.rpm`. Pour l'AppImage, lancez `chmod +x` dessus, puis démarrez-la. Les paquets nécessitent WebKitGTK 4.1.

Chaque version contient un fichier `SHA256SUMS.txt`, si vous préférez vérifier plutôt que faire confiance.

## Le premier lancement

La configuration choisit un modèle adapté à votre matériel et vous demande de le confirmer. Le téléchargement démarre quand vous passez l'étape du modèle, depuis Hugging Face. Le premier modèle pèse entre environ 1 Go et 57 Go sur la plupart des machines, selon le matériel.

Quand vous envoyez votre premier message, Draggy charge le modèle en mémoire. Lors des lancements ultérieurs, le modèle reste sur le disque jusqu'à l'envoi d'une invite, donc l'ouverture de l'application est instantanée.

## Mises à jour {#updates}

Windows, macOS et Linux utilisent tous l'updater de Tauri, avec un flux de mises à jour signé. Draggy vérifie au lancement, puis toutes les six heures. Une mise à jour trouvée au lancement s'installe dans la petite fenêtre de démarrage, puis Draggy redémarre sur la nouvelle version. **Démarrer sans mettre à jour** ouvre Draggy tout de suite. Si la vérification ne reçoit pas de réponse en quelques secondes, Draggy démarre quand même. Une mise à jour trouvée plus tard attend dans Réglages, Général, sous Mises à jour, avec son jour de publication, sa taille de téléchargement quand le flux l'indique, et ses notes de version. Rien ne se télécharge avant que vous choisissiez **Installer et redémarrer** ; **Plus tard** replie l'offre jusqu'au prochain redémarrage de Draggy. **Rechercher des mises à jour** sur la même page vérifie tout de suite et donne la raison quand une vérification échoue. Tant qu'une mise à jour attend, **Mettre à jour vers la dernière version** dans la barre de titre ouvre cette page. La page indique aussi la version de Draggy, de son cœur, du moteur local et de l'image du bac à sable. Le moteur local se met à jour seul : au plus tous les trois jours, et à chaque vérification que vous lancez, Draggy cherche une build plus récente de llama.cpp dont GitHub a publié la somme de contrôle. Quand le moteur ne sert pas, Draggy la télécharge, la teste en arrière-plan, passe dessus et supprime l'ancienne. Quand le moteur sert, la mise à jour attend une vérification suivante. Il garde le type de build que vous avez (un moteur CUDA reste CUDA et un moteur ROCm qui fonctionne reste ROCm), sauf qu'un moteur Vulkan ou CPU passe sur CUDA dès qu'un pilote NVIDIA est présent, et une version qui ne propose pas ce type est ignorée. Si vous y désactivez **Mise à jour automatique au démarrage**, Draggy vérifie toujours, mais n'installe rien au lancement et ne télécharge de lui-même aucune build du moteur ; une build plus récente du moteur apparaît sur la page Mises à jour avec un bouton **Installer**. Démarrer un modèle local remplace quand même une build du moteur qui ne peut pas utiliser votre carte graphique, que ce réglage soit activé ou non. Les builds lancées depuis les sources ne se mettent pas à jour.

**Canal** sur la même page choisit **Versions publiées**, les builds numérotées, ou **Main (versions de développement)**, qui installe la dernière build de développement de `main` dès qu'elle est sortie.

Pour supprimer Draggy, voyez [Désinstaller](doc:privacy#désinstaller) sur la page confidentialité.
