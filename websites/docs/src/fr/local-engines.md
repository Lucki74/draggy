---
title: "Moteurs locaux"
description: "Le moteur de Draggy, colibri et les serveurs locaux que Draggy peut utiliser."
section: providers
---

## Sur cet ordinateur

Le moteur Draggy vient en premier, avec les modèles téléchargés dans `Paramètres → Modèles`. En dessous, les serveurs locaux que Draggy connaît : [colibri](doc:glossary#colibri), Ollama, LM Studio, llama.cpp server, vLLM, SGLang, Jan, LocalAI, KoboldCpp, text-generation-webui, GPT4All, llamafile et Lemonade.

> [!NOTE]
> Le moteur colibri sert aux grands modèles à mélange d'experts qui ne tiennent pas en mémoire. Il lit des parties du modèle sur le disque au fur et à mesure, il est donc lent.

Lancez le serveur, puis appuyez sur **Rechercher**. Draggy demande au système quels ports sont ouverts sur cet ordinateur et liste les serveurs qui répondent avec une liste de modèles. Il laisse de côté les ports des bases de données, des imprimantes et d'autres programmes qui ne sont pas des serveurs de modèles. Un serveur qui demande une clé API est listé aussi, et vous saisissez la clé en l'ajoutant. Un serveur que Draggy ne sait pas nommer apparaît comme **OpenAI-compatible server** : ajoutez-le seulement si vous savez de quel programme il s'agit. Pour un serveur sur une autre machine, indiquez son **Adresse** sous **Avancé**. Certains serveurs partagent un port par défaut (colibri, vLLM et Lemonade sur 8000 ; llama.cpp, LocalAI et llamafile sur 8080), donc une recherche peut afficher le mauvais.

## API locale

Draggy peut aussi servir ses propres modèles à d'autres programmes. Elle est désactivée par défaut, écoute sur `127.0.0.1:11500`, parle les formats d'OpenAI, d'Anthropic et d'Ollama, demande une clé et traite deux requêtes à la fois par défaut. Elle se trouve sous `Paramètres → API`.
