---
title: "Herramientas y capacidades"
description: "Búsqueda, el navegador, documentos, archivos y ejecución de código."
section: control
---

## Crear archivos

Word a partir de Markdown, PowerPoint con un título por diapositiva, Excel a partir de CSV o HTML, y PDF compuestos por el motor del navegador. Adjunta cualquiera de ellos de vuelta y Draggy los lee. Un PDF escaneado no tiene texto que extraer, y Draggy lo indica.

Las habilidades de Word, Excel, PowerPoint y PDF están siempre activas y no se pueden desactivar. El modelo carga la que corresponde antes de escribir el archivo.

Los tipos de archivo ejecutables y de script se rechazan al crear un documento o al abrir un archivo. Los scripts e instaladores se abren en su carpeta en lugar de ejecutarse.

## Ejecutar código

El agente ejecuta comandos de terminal y scripts en la carpeta del proyecto mediante el panel de terminal. En Windows, Linux y los Mac con Apple silicon se ejecutan en un [entorno aislado](doc:permissions#sandbox). Cada comando respeta el modo de permisos activo. Un comando largo pasa a una tarea en segundo plano, que el modelo puede leer, esperar o detener. Los comandos también pueden ejecutarse en un contenedor Docker o en un host SSH; [el entorno aislado](doc:permissions#sandbox) explica cómo.

Tras una edición, el agente pide al servidor de lenguaje del archivo los errores y corrige los que encuentra. Draggy busca los servidores en tu `PATH`, y **Servidores de lenguaje** en los ajustes de Code los lista; instala uno para activarlo. **Informar de advertencias** envía las advertencias al agente además de los errores.

El mapa del repositorio conoce los símbolos del proyecto y quién los llama, y el agente puede buscar código con él.

## Worktrees

**Nueva tarea en un worktree** da a una tarea su propio worktree de git y su rama, para que trabaje aparte de tu copia. Cuando la tarea termina, una tarjeta ofrece **Squash y fusionar**, **Avance rápido** o **Descartar**.

## GitHub

`Ajustes → Code → Preferencias` tiene **Iniciar sesión** para GitHub. Abre github.com, donde escribes el código que muestra Draggy. El agente puede entonces abrir pull requests y leer comentarios de revisión, issues y registros de CI, y la tarjeta de un pull request tiene un botón **Arreglar CI**.

## La carpeta del chat

En Windows, cada conversación de Chat tiene su propia carpeta. Los archivos que crea el modelo se guardan allí, y sus comandos se ejecutan allí, en el [entorno aislado](doc:permissions#sandbox) y sin red cuando ya está preparado. El entorno aislado tiene Python 3, así que los scripts se ejecutan allí sin instalar nada. **Abrir la carpeta del chat** la abre en el Explorador, el panel Archivos muestra lo que contiene, y un archivo se abre en una pestaña de vista previa que puedes editar. La carpeta se elimina con el chat.

## Tus propios documentos

Apunta `Ajustes → Chat → Biblioteca` a una carpeta y su contenido se indexa en tu equipo, y luego se busca por significado.

**Documentos**, en los ajustes de un proyecto, añade carpetas que solo buscan los chats de ese proyecto. El chat y otros proyectos nunca las ven, y las respuestas citan las fuentes que usaron. Los embeddings se calculan por defecto en el motor de Draggy, o a través de una API compatible con OpenAI, y el índice puede guardarse en Qdrant o Chroma.

## Desactivar herramientas

Una herramienta que no está disponible en este momento no aparece en la lista que ve el modelo. La búsqueda web se desactiva cuando la pones en **Desactivado**, y las herramientas web se van con ella.
