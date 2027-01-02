---
title: "Permisos"
description: "Cinco modos, desde solo proponer hasta trabajar por su cuenta."
section: control
---

Cada llamada a una herramienta pasa por una comprobación antes de ejecutarse, tanto las herramientas integradas como las de extensiones.

| Modo | Lee | Edita | Borra | Comandos |
| --- | --- | --- | --- | --- |
| Solo planificar | Sí | No | No | No |
| Preguntar antes | Sí | Pregunta | Pregunta | Las de solo lectura se ejecutan, el resto pregunta |
| Inteligente | Sí | Sí | Pregunta | Las de solo lectura y las de bajo riesgo se ejecutan, el resto pregunta |
| Turbo | Sí | Sí, en el proyecto | Sí, en el proyecto | En el entorno aislado |
| [YOLO](doc:glossary#auto) | Sí | Sí | Sí | Sí |

![El menú de modos de permiso abierto en un proyecto, con Solo planificar, Preguntar antes, Inteligente, Turbo y YOLO, y Inteligente elegido.](shot:app-permission-modes)

> [!WARNING]
> **YOLO** no tiene entorno aislado y alcanza todo el equipo. Úsalo en equipos que puedas restaurar.

**Inteligente** es el valor por defecto. Cada edición se muestra como una diferencia y se puede deshacer. Chat, que no tiene carpeta de proyecto, funciona en **Turbo** sin avisos, así que sus comandos se quedan en el entorno aislado y piden permiso donde no lo hay. En Code, `Ajustes → Permisos → Los proyectos nuevos empiezan en` fija el modo con el que empieza un proyecto nuevo.

En el panel del navegador, el agente hace clic y escribe en cualquier sitio sin preguntar, en todos los modos menos **Solo planificar**. Draggy sigue preguntando antes de que el agente:

- pulse un botón que parece pagar, enviar, publicar, eliminar o cambiar los permisos de alguien
- envíe un formulario con Intro y, en algunos casos, con su botón. Una búsqueda sencilla no pregunta
- pulse algo que Draggy no puede leer, como un botón sin nombre

Puedes responder **Permitir una vez**, **Permitir durante esta sesión** o **Denegar**. Si no respondes en dos minutos, cuenta como no. Las contraseñas, los números de tarjeta y los códigos de un solo uso los escribes tú. A Draggy se le puede escapar un botón o un campo así, así que vigila al agente en los sitios donde tienes la sesión iniciada.

## El entorno aislado {#sandbox}

En Windows, los comandos se ejecutan en un contenedor de WSL, en todos los modos menos **YOLO**. Funciona como la VM de Linux que se describe más abajo: solo ve la carpeta del proyecto, que se puede escribir en todos los modos, y allí la carpeta `.git` del proyecto es de solo lectura. No tiene red salvo que actives **Red en el entorno aislado**, y entonces solo llega a internet a través del proxy de Draggy. Todo lo que quede fuera de la carpeta del proyecto necesita tu sí antes, y el modelo tiene que pedirlo. **YOLO** no tiene entorno aislado y abarca todo el equipo. Pide una confirmación al activarlo, y un comando puede pedir permisos de administrador, lo que abre el aviso de Windows.

El instalador de Draggy prepara WSL en una instalación nueva. Windows pide permisos de administrador y puede necesitar un reinicio. Una actualización automática no lo prepara: en ese caso, la línea encima del cuadro de mensaje ofrece **Preparar WSL**, que hace el mismo paso cuando aceptas. Cuando WSL ya funciona, Draggy descarga la imagen del entorno aislado, unos 470 MB para Estándar, y la comprueba con el hash que lleva Draggy. Hasta entonces, o si WSL no puede arrancar, una línea encima del cuadro de mensaje te dice por qué y cada comando te pide permiso.

En Linux y en los Mac con Apple silicon, los comandos se ejecutan en una máquina virtual Debian que solo ve la carpeta del proyecto, en todos los modos menos **YOLO**. Cada proyecto tiene su propia VM: arranca al abrir un chat que puede ejecutar comandos, se detiene tras cinco minutos sin uso y siempre empieza desde un disco limpio, así que solo duran los cambios en la carpeta del proyecto. La carpeta del proyecto se puede escribir en todos los modos. La VM no tiene red salvo que actives **Red en el entorno aislado** en la página Entorno aislado de los ajustes. Entonces los comandos solo llegan a internet a través de un proxy que Draggy ejecuta en tu ordenador: solo salen las herramientas que usan las variables `HTTP_PROXY` y `HTTPS_PROXY`, y no se puede llegar a nada de tu red local ni de este ordenador. El proxy solo se conecta a los puertos 80 y 443, así que un remoto de git por SSH no funciona; usa su dirección https. Si un comando de la VM crea un repositorio git, o cambia la configuración, los hooks o los atributos de uno, una línea encima del cuadro de mensaje muestra su ruta. Draggy lo deja donde está: un editor o una terminal que ejecute git ahí podría ejecutar lo que contiene. Si fue la VM la que creó el repositorio, el git de Draggy queda desactivado para ese proyecto hasta que lo borres. La primera vez, Draggy te pregunta antes de descargar el disco de Debian, unos 470 MB para Estándar, y lo comprueba con el hash que lleva Draggy. En un Mac, la descarga incluye también el kernel con el que arranca la VM, unos 490 MB en total. Hasta entonces, o si la VM no puede arrancar (por ejemplo, sin /dev/kvm), una línea encima del cuadro de mensaje te dice por qué y cada comando te pide permiso. Las tareas en segundo plano también se ejecutan en el entorno aislado.

**Herramientas preinstaladas**, en la configuración inicial y en la página Entorno aislado de los ajustes, elige con qué viene el entorno aislado. Uno nuevo recibe **Estándar**, y uno instalado antes de que se publicara Estándar sigue en **Mínimo** hasta que lo cambies.

| Opción | Herramientas | Descarga |
| --- | --- | --- |
| Mínimo | Git, herramientas de compilación, Python, Node.js y npm | Unos 190 MB |
| Estándar | Mínimo más pandoc, ffmpeg, ImageMagick, reconocimiento de texto, SQLite y bibliotecas de Python para datos, gráficos y documentos | Unos 470 MB |
| Completo | Estándar más LibreOffice, Graphviz y más fuentes | Unos 590 MB |

La página **Entorno aislado** de los ajustes, común a Chat y a Code, indica si el entorno aislado está listo y, si no, por qué, lo prepara o lo reintenta, y cambia sus herramientas. También muestra el espacio en disco que ocupa: **Eliminar el entorno aislado** lo borra y deja tus chats y los archivos de tus proyectos. **Ejecutar comandos en**, en la misma página, elige dónde se ejecutan los comandos: **Sandbox de Draggy**, **Docker** o un **Host SSH**. Docker descarga la imagen que indiques una vez, después de que aceptes, y luego ejecuta cada comando en un contenedor con la carpeta del proyecto montada. Un host SSH sale de `~/.ssh/config`; los archivos cambiados allí se sincronizan de vuelta con el proyecto, y cada cambio se puede deshacer. Cuando un comando elimina allí la mayor parte del proyecto, Draggy conserva los archivos en este equipo y lo indica en la salida del comando. Cuando la opción elegida no puede ejecutar un comando, este se ejecuta en el entorno aislado propio de Draggy.

En macOS, Draggy solo es compatible con Apple silicon. Los Mac con procesador Intel no son compatibles. En uno de ellos, los comandos se ejecutan directamente en tu ordenador y cada uno te pide permiso antes, salvo en **YOLO**.

Los ganchos no pasan por el entorno aislado. Los que añades en **Ajustes > Ganchos**, y los del archivo `.draggy/hooks.json` de un proyecto una vez que confías en él, se ejecutan en este equipo con tus permisos en todos los modos, en Windows, macOS y Linux. La confianza se basa en el texto exacto del archivo, pero un gancho puede ejecutar un script del proyecto, y ese script puede cambiar más tarde.

Un gancho PreToolUse que no da respuesta detiene la llamada a la herramienta que revisa, en todos los modos. El modelo recibe el motivo cada vez, y el chat te muestra la causa y dónde arreglar o desactivar el gancho, una vez por chat. Estos casos bloquean:

- El gancho no puede arrancar: su shell no está instalado, el shell no encuentra su comando o no puede ejecutarlo, o falta la carpeta del proyecto. También cuenta un script de gancho que usa un comando que no está instalado, porque el shell informa de los dos casos igual.
- El gancho pasa de su límite de tiempo, 60 segundos salvo que pongas otro, 600 como máximo.
- El propio proceso del gancho se detiene antes de terminar. Si lo que se detiene es un programa que el gancho inició, el gancho termina con un código de salida y cuenta como un gancho que falla. Detener tú el chat no cuenta. En Windows un gancho detenido termina con un código de salida, así que allí cuenta como un gancho que falla.
- En un proyecto cuyos ganchos aprobaste, `.draggy/hooks.json` ya no es un objeto JSON, o su valor `hooks` no es un objeto. Todas las llamadas a herramientas de ese proyecto se detienen hasta que arregles el archivo en un editor o lo borres.

Estos casos no bloquean:

- Un gancho que termina con un código distinto de 0 y 2. La llamada a la herramienta sigue adelante y el chat indica el gancho y el error.
- Los ganchos Stop, PostToolUse y SessionStart. Solo muestran el aviso.

## Leer nunca pregunta

En cualquier modo, incluido el de planificar: leer y listar archivos, buscarlos, el estado de git y las diferencias, la búsqueda web, tu biblioteca de documentos, cargar una habilidad, escribir el plan. En **Preguntar antes** e **Inteligente**, un comando de git que muestra el contenido de archivos, como `git diff`, pregunta en cuanto una regla No permitir nunca para una ruta vale en el proyecto, porque podría mostrar el archivo bloqueado.

## La tarjeta de permisos

![Un proyecto en Inteligente, con una tarjeta que pide aprobación para ejecutar npm test y los botones para responder.](shot:app-settings-code)

| Botón | Alcance |
| --- | --- |
| Permitir una vez | Esta llamada. La siguiente vuelve a preguntar. |
| Permitir en esta tarea | Este tipo de llamada hasta el final de la respuesta. |
| Permitir siempre aquí | Recordado para este proyecto. En un comando abarca el prefijo, así que permitir `npm run` abarca todos los scripts. |
| No | Rechazado. El modelo sigue sin ello. |

Cuando ningún entorno aislado está listo, también en macOS, un comando que se ejecutaría en tu equipo te pregunta cada vez, en todos los modos salvo **YOLO**. La tarjeta ofrece entonces solo **Ejecutar una vez en este equipo** y **No**: un **Permitir siempre aquí** anterior y una regla Permitir siempre no lo cubren, y una regla No permitir nunca lo sigue bloqueando. Si el entorno aislado no está preparado, la tarjeta ofrece también **Preparar el entorno aislado**, o **Preparar WSL** en Windows sin WSL, y después el comando se ejecuta en el entorno aislado. Mientras se prepara, la línea encima del cuadro de mensaje lo dice y los comandos esperan. Si falla, esa línea muestra el error y **Reintentar**.

`Ajustes → Permisos` enumera todo lo que has permitido, cada entrada con **Eliminar**.

## Inteligente {#smart}

**Inteligente** edita los archivos del proyecto sin preguntar y pregunta antes de borrar. Los comandos de solo lectura se ejecutan solos. Un pequeño modelo de riesgo de este equipo evalúa todos los demás, y uno de bajo riesgo se ejecuta en el entorno aislado sin preguntar. Uno que el modelo marca o no sabe valorar pregunta antes. También pregunta cualquier comando de una lista fija, como borrar fuera del proyecto, instalar paquetes o enviar datos a un sitio. Una regla No permitir nunca sigue bloqueando.

El modelo se descarga aparte. Hasta que esté, **Inteligente** pregunta antes de cada comando que haga algo más que leer. Para obtenerlo, elige **Inteligente** en el menú. Draggy pregunta antes de descargar el modelo y ONNX Runtime. Los dos se ejecutan solo en este equipo y sirven para todos los proyectos en **Inteligente**. `Ajustes → Permisos → Quitar el modelo de riesgo` borra los dos. Donde no hay un entorno aislado listo, **Inteligente** pregunta antes de cada comando y no ofrece la descarga.

**Inteligente** sustituyó al modo **Aceptar cambios**, y los proyectos y las rutinas pasaron a él. Si el modelo de riesgo ya estaba descargado con las Aprobaciones inteligentes desactivadas, pasaron a **Preguntar antes**.

`Ajustes → Permisos` guarda reglas que valen en todos los modos. Elige **Permitir siempre** o **No permitir nunca**, un tipo (comando, ruta, herramienta o sitio web), la regla y dónde se aplica: todos los proyectos o uno. Una regla No permitir nunca gana a cualquier modo y a cualquier Permitir siempre, así que un comando bloqueado sigue bloqueado incluso en **YOLO**. Una ruta bloqueada también detiene un comando que nombra el archivo, uno con un comodín que coincide con él y uno que borra o mueve la carpeta donde está. Para una regla con comodín, Draggy no mira dentro de las carpetas de paquetes instalados y de compilación, como `node_modules`, `.venv` y `target`, antes de que se borren. En una ruta, `*` y `?` sustituyen partes de un nombre: `*.pem` abarca esos archivos en todas las carpetas del proyecto y `src/*.pem` solo los de `src`. Un nombre sin comodín, como `.env`, abarca el de la carpeta del proyecto, y `**/.env` lo abarca en todas las carpetas. Una ruta de Permitir siempre no abarca un enlace que lleva fuera de ella. Una tarea que trabaja en su propio worktree sigue las reglas del proyecto del que partió, y [`draggy acp`](doc:acp) solo sigue las reglas No permitir nunca que valen para todos los proyectos. Una regla de comando abarca las palabras que nombra, así que `git push --force` no abarca `git push --force-with-lease` ni `git push origin +main`. Un comando que devuelve todo el proyecto a un estado anterior, como `git reset --hard`, aún puede cambiar un archivo bloqueado. Un programa que inicie el comando aún puede abrir el archivo de otra forma, así que guarda fuera de la carpeta del proyecto lo que deba seguir siendo privado.
