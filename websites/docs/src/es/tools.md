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

El agente ejecuta comandos de terminal y scripts en la carpeta del proyecto mediante el panel de terminal. En Windows y Linux se ejecutan en un [entorno aislado](doc:permissions#sandbox), salvo en YOLO. Cada comando respeta el modo de permisos activo. Un comando largo pasa a una tarea en segundo plano, que el modelo puede leer, esperar o detener.

## La carpeta del chat

En Windows, cada conversación de Chat tiene su propia carpeta. Los archivos que crea el modelo se guardan allí, y sus comandos se ejecutan allí: en el [entorno aislado](doc:permissions#sandbox) y sin red cuando ya está instalado, hasta entonces en tu ordenador después de que apruebes cada uno, y en YOLO en tu ordenador sin preguntar. El entorno aislado trae Python 3, así que allí los scripts se ejecutan sin instalar nada. **Abrir la carpeta del chat** la abre en el Explorador, el panel Archivos muestra lo que contiene, y un archivo se abre en una pestaña de vista previa que puedes editar. La carpeta se elimina con el chat.

## Tus propios documentos

Apunta `Ajustes → Chat → Biblioteca` a una carpeta y su contenido se indexa en tu equipo, y luego se busca por significado.

## Desactivar herramientas

Una herramienta que no está disponible en este momento no aparece en la lista que ve el modelo. La búsqueda web se desactiva cuando la pones en **Desactivado**, y las herramientas web se van con ella.
