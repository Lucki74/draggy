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
| Aceptar cambios | Sí | Sí | Pregunta | Las de solo lectura se ejecutan, el resto pregunta |
| Turbo | Sí | Sí, en el proyecto | Sí, en el proyecto | En el entorno aislado |
| [YOLO](doc:glossary#auto) | Sí | Sí | Sí | Sí |

![El menú de modos de permiso abierto en un proyecto, con Solo planificar, Preguntar antes, Aceptar cambios, Turbo y YOLO, y Aceptar cambios elegido.](shot:app-permission-modes)

> [!WARNING]
> **YOLO** no tiene entorno aislado y alcanza todo el equipo. Úsalo en equipos que puedas restaurar.

**Aceptar cambios** es el valor por defecto. Cada edición se muestra como una diferencia y se puede deshacer. Chat, que no tiene carpeta de proyecto, funciona sin avisos. En Code, `Ajustes → Code → Preferencias → Los proyectos nuevos empiezan en` fija el modo con el que empieza un proyecto nuevo.

El panel del navegador pide permiso antes de que el agente actúe en un sitio: **Permitir una vez** o **Permitir durante esta sesión**.

## El entorno aislado {#sandbox}

Fuera de **YOLO**, los comandos se ejecutan en un entorno aislado que solo ve la carpeta del proyecto: una máquina virtual Debian en Linux, un contenedor WSL en Windows. Todo lo que quede fuera de la carpeta del proyecto necesita tu sí antes, y el modelo tiene que pedirlo. **YOLO** no tiene entorno aislado y abarca todo el equipo. Pide una confirmación al activarlo, y en Windows un comando puede pedir permisos de administrador, lo que abre el aviso de Windows.

Cada proyecto tiene su propio entorno aislado: arranca al abrir un chat que puede ejecutar comandos, se detiene tras cinco minutos sin uso y siempre empieza desde un disco limpio, así que solo duran los cambios en la carpeta del proyecto. La carpeta del proyecto se puede escribir en todos los modos. El entorno aislado no tiene red salvo que actives **Red en el entorno aislado** en la configuración de Code. Entonces los comandos solo llegan a internet a través de un proxy que Draggy ejecuta en tu ordenador: solo salen las herramientas que usan las variables `HTTP_PROXY` y `HTTPS_PROXY`, y no se puede llegar a nada de tu red local ni de este ordenador. Si un comando del entorno aislado crea un repositorio git, o cambia la configuración, los hooks o los atributos de uno, una línea encima del cuadro de mensaje muestra su ruta. Draggy lo deja donde está: un editor o una terminal que ejecute git ahí podría ejecutar lo que contiene. Si fue el entorno aislado el que creó el repositorio, el git de Draggy queda desactivado para ese proyecto hasta que lo borres. La primera vez, Draggy te pregunta antes de descargar la imagen de Debian, unos 155 MB, y la comprueba con el hash que lleva Draggy. Hasta entonces, o si el entorno aislado no puede arrancar (por ejemplo, sin /dev/kvm en Linux, o con la virtualización desactivada en Windows), una línea encima del cuadro de mensaje te dice por qué y cada comando te pide permiso. Las tareas en segundo plano todavía no se ejecutan en el entorno aislado.

En Windows, el entorno aislado necesita WSL. Si falta, el instalador de Draggy lo instala en la primera instalación: Windows te pide permisos de administrador una vez y después hay que reiniciar. Tras el reinicio, Draggy descarga la imagen y termina la configuración por su cuenta. Las actualizaciones no preguntan nada. Si dijiste que no, o instalaste en modo silencioso, la línea encima del cuadro de mensaje te dice cómo prepararlo más tarde: vuelve a ejecutar el instalador, o ejecuta `wsl --install --no-distribution` en un terminal abierto como administrador y reinicia Windows.

Los ganchos no pasan por el entorno aislado. Los que añades en **Ajustes > Código > Ganchos**, y los del archivo `.draggy/hooks.json` de un proyecto una vez que confías en él, se ejecutan en este equipo con tus permisos en todos los modos, en Windows, macOS y Linux. La confianza se basa en el texto exacto del archivo, pero un gancho puede ejecutar un script del proyecto, y ese script puede cambiar más tarde. Si un gancho no arranca, se pasa de tiempo o falla, la llamada a la herramienta sigue adelante y el chat indica el gancho y el error.

## Leer nunca pregunta

En cualquier modo, incluido el de planificar: leer y listar archivos, buscarlos, el estado de git y las diferencias, la búsqueda web, tu biblioteca de documentos, cargar una habilidad, escribir el plan.

## La tarjeta de permisos

![Un proyecto en Aceptar cambios, con una tarjeta que pide aprobación para ejecutar npm test y los botones para responder.](shot:app-settings-code)

| Botón | Alcance |
| --- | --- |
| Permitir una vez | Esta llamada. La siguiente vuelve a preguntar. |
| Permitir en esta tarea | Este tipo de llamada hasta el final de la respuesta. |
| Permitir siempre aquí | Recordado para este proyecto. En un comando abarca el prefijo, así que permitir `npm run` abarca todos los scripts. |
| No | Rechazado. El modelo sigue sin ello. |

`Ajustes → Code → Proyectos` enumera todo lo que has permitido, cada entrada con **Eliminar**.

`Ajustes → Code → Permisos` guarda reglas que valen en todos los modos. Elige **Permitir siempre** o **No permitir nunca**, un tipo (comando, ruta, herramienta o sitio web), la regla y dónde se aplica: todos los proyectos o uno. Una regla No permitir nunca gana a cualquier modo y a cualquier Permitir siempre, así que un comando bloqueado sigue bloqueado incluso en auto.
