---
title: "Privacidad y datos"
description: "Qué sale de la máquina, qué se guarda y dónde."
section: fix
---

Draggy no tiene cuenta y no envía telemetría. Las solicitudes que hace, como las comprobaciones de actualizaciones y las descargas de modelos, llegan a los hosts listados abajo. Salvo que añadas un proveedor en la nube, el modelo que te responde es un proceso en tu propio ordenador, al que se llega por `127.0.0.1`.

## Qué llega a la red

| Qué | Dónde |
| --- | --- |
| Descargas de modelos | Hugging Face (huggingface.co). Los motores vienen de GitHub |
| Búsquedas web | El proveedor que elijas. En automático se consultan varios a la vez. |
| Páginas leídas o abiertas | Ese sitio |
| Iconos de resultados | El sitio de cada resultado, no un servicio de favicons |
| Imágenes en las respuestas | El sitio de la imagen, después de que hagas clic. Las imágenes de upload.wikimedia.org, commons.wikimedia.org, images.pexels.com, cdn.pixabay.com y live.staticflickr.com se cargan enseguida, sin cabecera Referer |
| Listas del bloqueador de anuncios | GitHub (listas de uBlock Origin, EasyList y AdGuard) y oisd.nl (OISD), en segundo plano mientras el bloqueo está activado |
| Precios para la visualización de costes y tipos de cambio | GitHub (lista de precios de LiteLLM), OpenRouter (lista de modelos) y api.frankfurter.dev. Solo solicitudes GET, sin datos del chat |
| Modelos de voz | Hugging Face, en el primer uso, o durante la configuración si marcas Voz |
| Comprobación y descarga de actualizaciones | Versiones en GitHub |
| Comprobación de conexión en la primera configuración | Hugging Face, una solicitud, cuando no hay ningún modelo instalado |
| Extensiones que activas | npm, y luego ese servicio |
| Un proveedor en la nube que añades | Ese proveedor |
| Un modelo de imagen en la nube que eliges | Ese proveedor |
| Una voz en la nube que aceptas | Ese proveedor, solo el texto de la respuesta del asistente |
| Iniciar sesión con ChatGPT o Claude | OpenAI o Anthropic, a través de la herramienta o protocolo del proveedor |
| Claude Code, al iniciar una sesión de Claude | La API de Anthropic, una solicitud de inicio |
| El uso de un plan de Claude o ChatGPT con sesión iniciada | Anthropic u OpenAI, a través de la herramienta del proveedor, cuando se muestra el plan |
| Los iconos de los modelos en Uso y costes | Hugging Face, el avatar de la organización de un modelo local cuando ningún icono de familia encaja, guardado en el disco para cada organización |
| La lista de proveedores | draggy.org, como máximo una vez al día, una vez activado un proveedor en la nube |
| El navegador del agente en macOS y Linux | Google (storage.googleapis.com), la descarga de Chrome for Testing, después de que aceptes |
| Usar las herramientas de GitHub | api.github.com para pull requests, issues y CI |
| Aprobaciones inteligentes | Hugging Face para el modelo de riesgo y GitHub para ONNX Runtime, después de que aceptes |
| Sin límites | GitHub (uv y llama.cpp), PyPI y Hugging Face, cuando creas un modelo en tu equipo |
| Comandos en Docker | Docker Hub, la imagen de Debian, después de que aceptes |
| Acceso remoto | relay.draggy.org, o el relé que indiques, mientras el acceso remoto está activado y estás vinculando o tienes un dispositivo vinculado. Pasa mensajes cifrados que no puede leer |

La tabla enumera las solicitudes de Draggy. Los listados del bloqueador de anuncios siguen activos hasta que lo desactives en el panel del navegador. Draggy también hace una comprobación de conexión en la primera configuración, cuando no hay ningún modelo instalado. Para enviar menos solicitudes, pon la búsqueda web en **Desactivado**, deja las extensiones apagadas, no añadas proveedores, voces ni modelos de imagen en la nube. Las comprobaciones de actualizaciones no tienen interruptor. Las descargas de modelos y las voces de la primera vez siguen necesitando la red.

## Dónde se guarda todo

| Sistema | Carpeta |
| --- | --- |
| Windows | `%APPDATA%\Draggy` |
| macOS | `~/Library/Application Support/Draggy` |
| Linux | `$XDG_DATA_HOME/Draggy`, o `~/.local/share/Draggy` si esa variable no está definida |

Dentro: `draggy.db` para conversaciones y ajustes, `library.db` para el índice de documentos, `secrets.bin` para las claves de proveedores y las credenciales de extensiones cifradas (con la clave en `secrets.key` en macOS y en el almacén de claves del sistema en Linux), las carpetas de inicio de sesión de ChatGPT y Claude, y carpetas para los archivos creados, las carpetas de chat (`chats`), las copias de los archivos de los proyectos de Chat (`project-files`), las ejecuciones de código, los modelos de voz y los servidores instalados.

Los datos de las compilaciones de la era de Electron se trasladan a esta carpeta en el primer inicio, incluida la carpeta antigua `localai`. Copia la carpeta para hacer una copia de seguridad o cambiar de equipo, con Draggy cerrado. Bórrala para empezar de cero. Las credenciales de `secrets.bin` están ligadas a este equipo y a este usuario, así que vuelve a introducirlas en otro sitio.

## La clave en Linux {#the-key-on-linux}

La clave que abre `secrets.bin` está en el almacén de claves del escritorio, como GNOME Keyring, KWallet o KeePassXC, y `secrets.key` solo nombra la entrada. Una copia de la carpeta de datos, como una copia de seguridad, no abre así ninguna de tus claves guardadas. Los programas que se ejecutan con tu cuenta todavía pueden pedírsela al almacén.

Draggy traslada la clave por sí solo en cuanto el almacén está desbloqueado. Hasta entonces la clave está en `secrets.key`, y las copias de seguridad anteriores al traslado aún la contienen.

Desactiva **Usar el almacén de claves del sistema** en **Ajustes > Datos** para volver a escribir la clave en `secrets.key`. Hazlo antes de restablecer el almacén o de volver a una versión anterior de Draggy, que no sabe leer la clave del almacén.

Si tu equipo inicia la sesión por sí solo, el almacén suele quedar bloqueado después de cada arranque, y Draggy no puede usar tus claves guardadas hasta que lo desbloquees. Para evitarlo, desbloquéalo una vez y luego desactiva la opción.

`draggy acp` nunca pide desbloquear el almacén. En una sesión sin escritorio, como SSH, no puede leer las claves trasladadas, salvo que el almacén ya esté abierto allí.

Si el almacén se ha perdido para siempre, las claves guardadas también. Cierra Draggy y borra `secrets.key`. Draggy crea entonces una clave nueva, conserva el `secrets.bin` anterior con otro nombre, y tú vuelves a introducir tus claves.

## Desinstalar

> [!NOTE]
> Quitar la aplicación deja esa carpeta, para que al reinstalar recuperes tus conversaciones. Borra la carpeta para eliminar todo lo que guarda Draggy, incluidas las carpetas de inicio de sesión de ChatGPT y Claude.
