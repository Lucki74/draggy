---
title: "Ajustes"
description: "Cada página de ajustes, y qué cambia cada una."
section: customize
---

Tres grupos. **Aplicación** es Draggy en conjunto; **Chat** y **Code** son cada lado por separado. `/settings` abre el lado en el que estás.

## Aplicación

| Página | Contiene |
| --- | --- |
| General | Idioma de la interfaz (inglés, francés, español o ruso), la línea de velocidad y memoria bajo cada respuesta, y en macOS y en el AppImage de Linux, la herramienta de línea de comandos, que enlaza `draggy` para [`draggy acp`](doc:acp) |
| Apariencia | Tema, color de acento y tamaño del texto: consulta [Apariencia](doc:appearance) |
| Actualizaciones | La versión de Draggy y de sus partes, **Buscar actualizaciones**, **Actualizar automáticamente al iniciar**, y el **Canal**: **Versiones publicadas**, o **Main (versiones de desarrollo)** para la última versión de desarrollo en cuanto está lista |
| Modelos | Cada modelo instalado, el explorador de Hugging Face para añadir más, [la ventana de contexto](doc:glossary#context-window), [el límite de compactación](doc:glossary#compaction) y un botón Descargar, además del modelo de imágenes (local o en la nube), el tamaño de las imágenes y el **Modelo auxiliar** |
| Proveedores | Servidores en este ordenador, claves de API y planes con inicio de sesión |
| Búsqueda web | Automática, Bing, Brave Search, DuckDuckGo, Ecosia, Mojeek, Yahoo o Startpage |
| Estadísticas | Coste, tokens y respuestas a lo largo del tiempo, cuánto has usado de los límites de cada plan, velocidad por modelo, presupuestos y precios editables. Las respuestas locales se valoran a la tarifa de OpenRouter del modelo en el que se basan |
| Memoria | **Usar la memoria**, **Guardar por su cuenta**, y lo que el asistente recuerda de ti y de tus proyectos, que puedes añadir, editar y borrar |
| Datos | Lo que se almacena, y borrar el historial |
| Diagnóstico | La carpeta de registros, y Exportar diagnóstico para informes de errores. La exportación reemplaza tu carpeta personal y tu nombre de usuario |
| Extensiones | Servidores, servidores remotos y habilidades |
| Acceso remoto | La vinculación de un teléfono u otro ordenador, los dispositivos ya vinculados y el relé |
| API local | Una API compatible con OpenAI en este ordenador, desactivada por defecto |

![Los ajustes generales de Draggy: idioma, y el interruptor que muestra la velocidad y la memoria mientras responde.](shot:app-settings-general)

Cuando una respuesta que tardó más de unos segundos está lista, o Draggy necesita tu permiso o una respuesta, y su ventana está en segundo plano, recibes una notificación del sistema con el título del chat. Haz clic en ella para abrir ese chat. **Avisarme cuando haya una respuesta lista**, en General, la desactiva.

## Chat y Code

Cada uno tiene sus **Preferencias**: su modelo, modo de pensamiento, acceso a la web e instrucciones personalizadas. Chat añade **Hablar** y **Biblioteca**. Code añade **Permisos** y **Proyectos**, donde cada proyecto guarda su modo de permisos, su `AGENTS.md` o `DRAGGY.md` y todo lo que hayas permitido siempre.

La página Biblioteca indexa una carpeta de documentos por significado, para que las búsquedas en Chat encuentren los fragmentos relevantes. La indexación necesita un modelo de embedding. Draggy usa el que hayas elegido, o elige uno adaptado a tu tarjeta gráfica, y lo descarga la primera vez que añades una carpeta. Cuando otro modelo toma el relevo, las carpetas que ya habías añadido se vuelven a indexar con él.

Las instrucciones personalizadas se añaden a cada conversación de ese lado.

Las Preferencias de Code también tienen **Subagentes** y **Modelos de los subagentes**. [Subagentes](doc:chat-and-code#subagents) explica ambos.

## Acceso remoto {#remote-access}

Abre `Ajustes → Acceso remoto`, pulsa **Vincular un dispositivo** y escanea el código QR con la cámara del teléfono o abre el enlace en el otro dispositivo. Un código sirve una vez y caduca a los 10 minutos. El ordenador tiene que seguir encendido, con Draggy abierto, mientras lo usas desde otro sitio.

En un teléfono hay cuatro pestañas: **Chat**, **Código**, **Modelos** y **Extensiones**. En un portátil, las sesiones quedan al lado de la conversación. Desde cualquiera de los dos puedes:

- Empezar, continuar y detener chats y sesiones de código, adjuntar fotos y cambiar el modelo, el esfuerzo y el modo de permisos.
- Leer los archivos de un proyecto, revisar sus cambios, confirmarlos en un commit y cambiar de rama.
- Usar una terminal en la carpeta del proyecto.
- Activar o desactivar tus servidores MCP y tus habilidades.

Cuando el agente pide permiso, cualquier dispositivo vinculado puede responder **Permitir una vez**, **Esta sesión** o **Denegar**. Los ajustes, las claves API y **Permitir siempre aquí** se quedan en el ordenador.

**Revocar** quita un dispositivo y **Revocar todos** los quita todos. Al desactivar **Permitir el acceso remoto** se cierra la conexión.

Los mensajes van cifrados de extremo a extremo y el relé solo ve texto cifrado. Draggy usa `relay.draggy.org`, o un relé que alojes tú, que se indica en **Avanzado**. El relé también sirve la pequeña página que abre la conexión, así que usa uno en el que confíes.

## La API local

Escucha solo en el bucle local, en `127.0.0.1:11500` salvo que cambies el puerto. Las solicitudes necesitan la clave, como token Bearer o en `x-api-key`. Una solicitud con cabecera `Origin`, que es lo que envía una página web, se rechaza salvo que añadas ese origen en **Acceso**. En la misma sección puedes permitir las rutas de Ollama sin la clave. Sirve `/v1/chat/completions`, `/v1/completions`, `/v1/embeddings`, `/v1/responses`, `/v1/messages`, `/v1/models` y las rutas de Ollama bajo `/api`.
