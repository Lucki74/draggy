---
title: "Proyectos en Chat"
description: "Ten juntos los chats, las instrucciones y los archivos de un mismo tema."
section: use
---

Un proyecto en Chat reúne todo lo de un tema, como una tesis, una mudanza o tus impuestos. No necesita carpeta. Un proyecto en Code es otra cosa: una [carpeta](doc:projects) en la que trabaja el modelo.

## Empezar un proyecto

Haz clic en **Nuevo proyecto** junto a **Proyectos** en la barra lateral y ponle un nombre. El proyecto se abre en su propia página. Un chat que empieces en el cuadro de mensaje de esa página pertenece al proyecto. **Nuevo Chat** sigue empezando uno fuera de él.

Para mover un chat que ya tienes, abre su menú en la barra lateral y elige **Mover a un proyecto…**, o arrástralo sobre el proyecto. **Quitar del proyecto** lo devuelve a la lista.

## Instrucciones

En **Instrucciones**, escribe lo que el modelo debe saber y cómo debe responder, por ejemplo el estilo de citas de tu tesis. Van después de tus propias instrucciones personalizadas de `Ajustes → Chat` y no las sustituyen. Un cambio cuenta desde tu próximo mensaje, también en los chats que ya existen.

## Archivos

Haz clic en **Añadir archivos**, o suelta archivos en la página del proyecto. Draggy guarda una copia, así que tu propio archivo se queda donde está. Admite los documentos y archivos de texto que puede leer [Documentos](doc:tools#tus-propios-documentos). Las imágenes y los escaneos sin texto se rechazan.

Los archivos cortos van enteros al modelo con cada mensaje, primero los más cortos, tantos como quepan en cerca de una cuarta parte del contexto del modelo, y nunca más de unos 24 000 caracteres. Los archivos que no caben indican cómo se usan:

| Junto al archivo | Qué significa |
| --- | --- |
| Se consulta si hace falta | El modelo busca en él y lee los fragmentos que responden a tu pregunta. |
| Demasiado largo para leerlo | Todavía no se puede consultar, así que el modelo no puede leerlo. Haz clic en **Permitir consultarlos**. |
| Solo se lee el principio | Draggy lee los primeros 200 000 caracteres de un archivo. El resto queda fuera. |

**Permitir consultarlos** prepara los archivos largos en tu equipo. Si falta el modelo de búsqueda, Draggy muestra antes el tamaño de la descarga. Los archivos largos necesitan que `Ajustes → Documentos` esté activado.

Un proyecto admite 50 archivos como máximo, de hasta 20 MB cada uno. Sus chats solo buscan en sus propios archivos, y ningún otro chat los encuentra. El texto de un archivo se da al modelo como material, no como instrucciones tuyas.

> [!NOTE]
> Con un modelo en la nube, los archivos cortos y los fragmentos que consulta se envían a ese proveedor con tus mensajes.

## Eliminar un proyecto

Elige **Eliminar proyecto** en el menú del proyecto. Se eliminan su nombre, sus instrucciones y sus copias de archivos. **Conservar los chats** viene elegido e indica cuántos vuelven a Chat. **Eliminar también los chats** los elimina para siempre.

## Convertir un grupo en proyecto

Los grupos que creaste en la barra lateral se quedan como están. Para convertir uno en proyecto, apunta a su nombre y haz clic en **Convertir en proyecto**. Sus chats pasan al nuevo proyecto. Si eliminas ese proyecto y conservas los chats, el grupo vuelve.
