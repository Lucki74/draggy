---
title: "Fournisseurs"
description: "Les serveurs que vous faites tourner, les fournisseurs cloud avec une clé d'API, et les offres que vous payez déjà."
section: providers
---

Draggy fait tourner des modèles sur cet ordinateur à lui seul. `Paramètres → Fournisseurs` sert à en ajouter d'autres : un serveur que vous faites déjà tourner, un fournisseur cloud avec une clé d'API, ou une offre ChatGPT ou Claude que vous payez déjà. Chacun a son groupe dans cette liste.

## Clés d'API

Appuyez sur **Ajouter un fournisseur** et choisissez-en un : OpenAI, Anthropic, Google Gemini, xAI, DeepSeek, Mistral, Groq, Nebius, Novita, SambaNova, SiliconFlow, OpenRouter et d'autres, ou Custom pour tout serveur compatible OpenAI. **Obtenir une clé** ouvre la page du fournisseur où la créer. Collez-la dans **Clé d'API** et appuyez sur **Tester**.

La page a deux volets : les fournisseurs à gauche, celui que vous avez choisi à droite. Un fournisseur peut avoir plusieurs clés. **Ajouter une autre clé** en ajoute une, avec un nom facultatif, et **Utiliser** choisit la clé que Draggy envoie.

La clé est chiffrée avant d'être enregistrée. Windows protège la clé de chiffrement avec votre compte utilisateur ; sur macOS, elle se trouve dans `secrets.key`, dans le dossier de données de Draggy, et sur Linux dans le [trousseau du système](doc:privacy#the-key-on-linux). Dans les deux cas, elle ne fonctionne que sur la même machine.

## Comptes

ChatGPT et Claude se connectent au lieu de prendre une clé. Draggy atteint chaque offre par l'outil ou le protocole de l'entreprise : Codex pour ChatGPT et Claude Code pour Claude. La page de connexion s'ouvre dans votre navigateur. Draggy n'a aucun champ de mot de passe pour ces comptes.

Ajouter OpenAI ou Anthropic demande quelle voie vous voulez : **Se connecter avec votre abonnement** ou **Utiliser une clé d'API**.

## Routage OpenRouter

OpenRouter envoie chaque requête à l'un des hébergeurs qui font tourner le modèle. La section **Routage** de sa page décide lequel la reçoit. Les autres fournisseurs n'ont pas cette section.

| Mode | Ce qu'il demande |
| --- | --- |
| Flex | L'hébergeur le moins cher d'abord, capacité flex plus lente comprise. Les autres sont essayés s'il échoue |
| Équilibré | Le choix d'OpenRouter |
| Nitro | L'hébergeur le plus rapide d'abord, capacité prioritaire comprise, qui peut coûter plus cher |
| Exacto | Les hébergeurs qui gèrent le mieux les appels d'outils |
| Personnalisé | Le niveau de service et l'ordre que vous réglez |

Changer le niveau de service ou l'ordre fait passer le mode à Personnalisé. La même section limite le prix, la vitesse et le délai, choisit les hébergeurs autorisés et leur ordre, et peut réserver les requêtes aux hébergeurs qui ne conservent pas les données ou ne s'en servent pas pour l'entraînement. Une règle peut laisser un modèle sans hébergeur ; la requête échoue alors.

Les règles valent pour tous les modèles OpenRouter. Pour donner les siennes à un modèle, choisissez-le dans **Ces règles s'appliquent à**. La liste contient les modèles de votre sélecteur. Le mode se change aussi depuis le sélecteur de modèle d'une discussion.

**Ce que Draggy envoie** montre les champs exacts ajoutés à la requête. La génération d'images n'utilise pas ces règles.

## Ce qui va où

| Groupe | Où tourne le modèle | Ce que cela coûte |
| --- | --- | --- |
| Sur cet ordinateur | Cet ordinateur | Rien |
| Clés d'API | Les serveurs du fournisseur | Chaque requête, facturée par le fournisseur |
| Comptes | Les serveurs de l'entreprise | Les limites de votre offre |

Ce que chacun envoie, et à qui, est sur la [page confidentialité](doc:privacy).
