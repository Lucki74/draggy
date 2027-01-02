---
title: "Registro de cambios"
description: "Dónde están las notas de versión y cómo se numeran las versiones."
section: reference
---

Cada compilación de Draggy es una release en GitHub, con sus notas e instaladores: [versiones de Draggy](https://github.com/Lucki74/draggy/releases).

## Compilación 21

- Las respuestas pueden incluir dibujos: páginas, gráficos y escenas 3D aparecen directamente en el chat. Consulta [Dibujos y escenas 3D](doc:chat-and-code#drawings).
- **Blanco** es un nuevo tema claro en `Ajustes → Apariencia`.
- Los ajustes están agrupados por tema, y la búsqueda encuentra cualquiera de ellos.
- **Avisarme cuando haya una respuesta lista**, en General, envía una notificación del sistema cuando una respuesta está lista o Draggy te necesita.
- El modo de voz habla inglés con siete voces y permite pulsar para hablar. Talk ahora también responde con los modelos que siempre razonan primero.
- El razonamiento y las llamadas a herramientas se muestran como líneas discretas, el menú de modelos muestra los logotipos y un texto largo pegado se convierte en una tarjeta en el cuadro de mensaje.
- Los subagentes pueden trabajar a la vez.
- La configuración inicial permite elegir la unidad donde se guardan los modelos.
- El panel del navegador bloquea anuncios en macOS y Linux.
- En macOS, las exportaciones a PDF tienen páginas A4 numeradas.
- Las respuestas en árabe y hebreo van de derecha a izquierda.
- Together AI ya no se ofrece para imágenes, porque deja de crearlas el 4 de enero. OpenAI retira su voz el 6 de enero, y Talk usa entonces una voz de tu ordenador.

## Compilación 20

- **Aprobaciones inteligentes**, en los ajustes de Code, deja que un pequeño modelo de riesgo en tu ordenador ejecute sin preguntar los comandos de bajo riesgo del sandbox. Lo que marca o no sabe valorar sigue preguntando. Está desactivado hasta que lo activas y aceptas descargar el modelo.
- Los comandos pueden ejecutarse en el sandbox de Draggy, en un contenedor Docker o en un host SSH de `~/.ssh/config`. Los comandos largos siguen en segundo plano mientras el agente trabaja, y los archivos cambiados en un host SSH vuelven a tu ordenador y se pueden deshacer.
- Tras una edición, los servidores de lenguaje del `PATH` informan de los errores al agente, y **Informar de advertencias** añade también las advertencias. **Servidores de lenguaje**, en los ajustes de Code, lista los que Draggy encontró.
- Un **Modelo auxiliar** hace los resúmenes, los títulos y los subagentes rápidos en un segundo motor junto al modelo principal. Draggy lo coloca en la GPU o en la CPU según quepa, y avisa cuando no hay sitio.
- **Nueva tarea en un worktree** da a una tarea su propio worktree de git y su rama. Al terminar, una tarjeta ofrece **Squash y fusionar**, **Avance rápido** o **Descartar**.
- La extensión **GitHub** pide un token de acceso personal. Con él, el agente también puede abrir pull requests y leer comentarios de revisión, issues y registros de CI, y la tarjeta de un pull request tiene un botón **Arreglar CI**.
- El mapa del repositorio conoce los símbolos y quién los llama, y el agente puede buscar código con él.
- **Documentos**, en los ajustes de un proyecto, añade carpetas que solo consultan los chats de ese proyecto, con las fuentes citadas en las respuestas. Los embeddings se calculan por defecto en el motor de Draggy, o con una API compatible con OpenAI, y el índice puede guardarse en Qdrant o Chroma.
- El acceso remoto permite que un teléfono u otro ordenador chatee con Draggy. Se empareja con un código QR en `Ajustes → Acceso remoto`. El relé solo pasa mensajes cifrados, y cualquier dispositivo vinculado puede responder a una aprobación. El bot de Telegram ya no existe.
- Las recetas reúnen un prompt, sus skills, sus servidores MCP y sus ajustes en un archivo `.draggy-recipe`. **Importar receta** y **Exportar receta** están en la página Rutinas, una receta puede ejecutarse como rutina y `draggy acp --recipe` abre una sesión de editor a partir de una.
- En macOS y Linux, el navegador del agente funciona con Chrome for Testing, que la configuración ofrece descargar. El panel del navegador tiene pestañas, **Abrir en el navegador del sistema**, y **Pausar**, **Detener** y **Tomar el control** mientras el agente lo maneja.
- **Sin límites** en el compositor pide respuestas sin negativas. Los modelos en la nube solo reciben el prompt, y un modelo local puede usar una versión sin restricciones de Hugging Face o una que Draggy crea en tu ordenador.
- **Exportar…** abre un diálogo con un formato y opciones para las llamadas a herramientas y el razonamiento. **Importar una sesión** está arriba de la barra lateral.
- Un proveedor puede tener varias claves de API. **Añadir otra clave** guarda una, y **Usar** elige cuál se ejecuta.
- **Añadir a favoritos** muestra un modelo bajo **Favoritos** en el menú de modelos.
- Una tarjeta de subagente abre la conversación del subagente, y puedes escribirle mientras se ejecuta.
- `Ajustes → Actualizaciones` tiene un canal: Versiones publicadas, o Main para las versiones de desarrollo.
- `Ajustes → Memoria` activa o desactiva la memoria y decide si Draggy guarda notas por su cuenta.
- `draggy acp` acepta `--recipe`, `--recipe-value` y `--recipe-servers`.

## Compilación 19

- Los comandos del agente van a un entorno aislado que solo ve la carpeta del proyecto, en todos los modos menos YOLO. No tiene red salvo que actives **Red en el entorno aislado**, y entonces solo llega a internet público, a través de un proxy que Draggy ejecuta en tu equipo.
- En Windows el entorno aislado es un contenedor WSL. Una instalación nueva prepara WSL, así que Windows pide permisos de administrador y puede necesitar un reinicio. Tras actualizar desde la compilación 18, la línea sobre el cuadro de mensaje ofrece **Preparar WSL**.
- En Linux el entorno aislado es una pequeña máquina virtual Debian que necesita `/dev/kvm`. Los Mac con Apple silicon ejecutan la misma máquina virtual. En macOS, Draggy solo es compatible con Apple silicon.
- Donde el entorno aislado no puede arrancar, la línea sobre el cuadro de mensaje dice por qué y cada comando te pregunta antes. YOLO ejecuta los comandos directamente en tu equipo.
- La herramienta de línea de comandos `draggy` viene con Draggy. El instalador de Windows te pregunta si quieres añadirla, los paquetes .deb y .rpm la ponen en `/usr/bin`, y en macOS y con el AppImage, **Herramienta de línea de comandos** en `Ajustes → General` la añade.
- Los ganchos ejecutan tus propios comandos antes y después de las llamadas a herramientas. El agente puede pasar una tarea a un subagente con su propio contexto, que aparece como una tarjeta que puedes detener.
- Las rutinas ejecutan un prompt guardado según un calendario. Un bot de Telegram puede hablar con Draggy, con las aprobaciones como botones.
- **Comparar modelos** envía un mismo prompt a dos, tres o cuatro modelos y muestra las respuestas lado a lado.
- **Volver atrás** lleva un chat y sus archivos a un mensaje anterior. Una sesión se puede exportar y cualquier chat se puede bifurcar.
- Draggy puede recordar notas breves sobre ti y tus proyectos, y puedes editarlas en el editor de memoria.
- `Ajustes → Extensiones` tiene una pestaña **Importar** que copia habilidades, instrucciones y servidores MCP de Claude Code y Codex. Las claves y los tokens nunca se copian.
- **Buscar** en `Ajustes → Proveedores` encuentra servidores locales como Ollama, LM Studio y colibri en los puertos habituales.
- El motor local se actualiza solo. Con **Actualizar automáticamente al iniciar** desactivado en `Ajustes → Actualizaciones`, Draggy no instala nada al arrancar y muestra un motor más nuevo con un botón **Instalar**.
- La pestaña Estadísticas muestra cuánto has usado de un plan de ChatGPT o Claude, incluso antes de tu primer chat.
- Los chats largos se resumen cuando queda una cuarta parte de la ventana del modelo. Los modelos locales la cuentan con el tokenizador del propio motor.
- El tamaño del texto se fija en píxeles, de 7 a 16, y se aplica a todo el texto de la app.
- **Añadir archivos** acepta vídeos. Las respuestas pueden dibujar diagramas Mermaid.
- Las imágenes de las respuestas que vienen de Wikimedia, Pexels, Pixabay y Flickr se cargan enseguida. Las demás se cargan tras un clic.

### Correcciones

- El motor que se descarga en el primer uso viene de una versión de llama.cpp con al menos tres días, y se rechaza un archivo sin suma de verificación publicada.
- Los chats vuelven a guardarse en la base de datos de Draggy, también mientras llega una respuesta, y los chats borrados siguen borrados.
- Las respuestas cortadas antes del final ya no aparecen como completas.
- Esc sobre una imagen abierta o en Ajustes ya no detiene al agente. Sobre una pregunta en espera, salta la pregunta y el turno sigue.
- Un mensaje que pones en cola durante una respuesta espera a la respuesta completa, y un seguimiento espera a que su propio proyecto esté en pantalla.
- Se rechaza editar un archivo que no es texto UTF-8 en lugar de estropearlo. Las herramientas de archivos ya no pueden cambiar nada dentro de una carpeta .git.
- Detener funciona mientras un modelo local aún lee un prompt largo. En macOS y Linux, el servidor del modelo local ya no sigue en marcha después de que Draggy se cierre o falle.
- Los modelos de Claude con razonamiento ya no fallan en el segundo mensaje ni al pulsar **Regenerar**.
- Las herramientas MCP reciben los argumentos de lista y objeto tal como se escribieron, y las herramientas con nombres largos funcionan.
- Cancelar Hablar cierra el micrófono al momento, y las respuestas largas con una voz en la nube ya no se cortan.
- Una página que abrió el agente en el navegador ya no puede llevarlo a una dirección de tu equipo o de tu red local.
- En Windows, un comando ejecutado como administrador se queda en su carpeta y su salida se lee bien, y Git Bash ya no deja su PATH y TEMP al siguiente comando.

## Compilación 18

- Las claves de API se guardan en cualquier Mac y sistema Linux. Las cifra un archivo de clave ligado al equipo, sin llavero del sistema.
- En macOS la ventana usa los botones del sistema, cerrarla deja Draggy en el Dock y los servidores MCP ya no añaden un segundo icono al Dock.
- Los chats se exportan en PDF, y la exportación a PDF funciona en macOS.
- Los ajustes tienen **Buscar actualizaciones** y un **Shell predeterminado** para los terminales nuevos, que si no abren tu shell de inicio de sesión.
- Los servidores MCP se instalan con el npm que trae Draggy.
- `Ajustes → Code → Permisos` tiene reglas **Permitir siempre** y **No permitir nunca** para un comando, una ruta, una herramienta o un sitio web, en todos los proyectos o en uno solo. Una regla No permitir nunca vale en todos los modos, auto incluido.
- Cualquier modelo se puede borrar desde `Ajustes → Modelos`, incluso el que está en uso. Cada rol pasa a un modelo que quede, y los modelos de embedding ya no aparecen como modelos de chat.

### Correcciones

- La barra de direcciones y los botones atrás y adelante del navegador funcionan en macOS y Linux.
- Las carpetas que no son repositorios Git ya no llenan el registro de errores de Git.

## Compilación 17

- Draggy funciona con la misma app Tauri en Windows, macOS y Linux.
- Draggy está disponible en macOS, para Mac con Apple silicon y macOS 14 o posterior. La app está firmada ad hoc, así que la primera vez haz clic derecho y elige **Abrir**.
- Linux recibe una AppImage junto a los paquetes .deb y .rpm.
- Cada sistema se actualiza desde su propio canal firmado. En Windows, la compilación 16 no puede actualizarse sola: instala la compilación 17 a mano una vez.
- Las herramientas de vídeo en macOS y Linux usan un ffmpeg incluido.
- Los modelos de un proveedor añadido tienen un interruptor y empiezan activados.
- La ventana de contexto se lee de las listas de modelos de llama.cpp y vLLM.

### Correcciones

- Añadir un proveedor Personalizado (compatible con OpenAI) vuelve a funcionar.
- El espacio libre en disco es correcto en macOS.
- El chat sigue visible cuando se ensancha el panel lateral.
- Las búsquedas web ya no vuelven vacías cuando un buscador muestra una comprobación antibots.

## Compilación 16

- Las compilaciones de macOS estaban en pausa; esta salió para Windows y Linux.
- Los errores de descarga dicen qué hacer ante un disco lleno, una carpeta sin permiso de escritura, una suma de verificación incorrecta o una dirección bloqueada.
- Las habilidades activadas más allá de la 40 siguen pudiendo usarse.

### Correcciones

- Las descargas de modelos en Windows ya no fallan con "URL refused by outbound security policy".
- Cerrar Draggy o un cierre inesperado ya no deja llama-server ni procesos de shell en marcha.
- Las herramientas MCP que solo dicen ser de lectura preguntan antes de ejecutarse, y las descargas web se detienen en 16 MiB.
- Cuando cambian varios archivos a la vez, se detectan todos, y los lienzos abiertos ya no se quedan desactualizados.
- Intro con un editor de métodos de entrada, Esc en menús y al renombrar, y Reintentar en la pantalla de error vuelven a funcionar.

## Compilación 15

### Correcciones

- La IA vuelve a poder leer los vídeos adjuntos.

## Compilación 14

- Se pueden adjuntar vídeos a un chat.
- La API local habla los formatos de herramientas y mensajes de Codex, Claude Code, Cline y Open WebUI.

### Correcciones

- Las respuestas en chats con sesión iniciada en una cuenta ya no salen vacías.
- Las llamadas a herramientas y los mensajes de seguimiento en chats de ChatGPT funcionan.
- Las llamadas a la herramienta de navegador aparecen como completadas en lugar de fallidas.

## Build 13

- Draggy arranca en una pequeña ventana que busca una actualización, la descarga y se reinicia con la nueva versión. **Iniciar sin actualizar** la omite.
- Tras una actualización, la ventana de arranque muestra la nueva versión.

### Correcciones

- Se instalan todas las habilidades de la biblioteca integrada.
- Los mensajes largos en alfabetos no latinos ya no se toman por binarios.

### Seguridad

- Los comandos ejecutados como administrador ya no pasan por una ventana oculta de PowerShell.

## Compilación 12

- Las respuestas muestran imágenes generadas o encontradas en la web. Haz clic para abrir el visor.
- Los modelos de imagen en la nube de un proveedor conectado aparecen en Ajustes, junto a los modelos locales.
- El modelo de voz en la nube y el nombre de la voz se eligen en los ajustes de Hablar.
- Las estadísticas valoran las respuestas locales a la tarifa de OpenRouter del modelo, con desglose por modelo.
- Una nota de guía se puede retirar y editar.
- La investigación marca las citas que no están en la página y enumera las fuentes de cada ejecución.

### Correcciones

- El modelo predeterminado en la nube se abre al iniciar.
- llama.cpp ya no reutiliza un contexto obsoleto.
- La búsqueda web durante la investigación espera al enfriamiento.
- El panel del navegador se abre cuando el agente visita una página.
- Se corrige el estado «Cargando modelo de voz».

### Seguridad

- Se bloquean las direcciones privadas resueltas por DNS.
- Se rechazan más tipos de ejecutables.
- Los scripts e instaladores se abren en su carpeta en lugar de ejecutarse.

## Compilación 11

Versión 3.0.11, etiqueta `b-11` en GitHub.

- La aplicación de Windows funciona con Tauri en lugar de Electron. Tus ajustes, chats y claves guardadas se conservan, y la instalación anterior se elimina tras la actualización.
- En Windows, los comandos del agente se ejecutan en un entorno aislado que ve la carpeta del proyecto y las herramientas de tu PATH.
- npm, npx, vitest y otras herramientas de Node preguntan una vez y luego se ejecutan fuera del entorno aislado, donde funcionan.
- **Permitir siempre aquí** abarca un prefijo de comando, así que permitir `npm run` abarca todos los scripts.
- El panel del navegador bloquea más anuncios, incluidos los filtros scriptlet, y su ventana separada tiene su propia barra.
- Los controles de la ventana se dibujan en la barra de título de la aplicación.

### Correcciones

- Los comandos de Node ya no se quedan colgados en el entorno aislado ni se reintentan durante decenas de pasos.
- El aviso de administrador del entorno aislado aparece una vez por equipo, no en cada inicio.
- Los comandos en el entorno aislado pueden listar las carpetas por encima del proyecto, así que PowerShell y `dir` funcionan ahí.

## Compilación 10

Versión 3.0.10, etiqueta `b-10` en GitHub.

- Draggy se actualiza solo en Windows, macOS y Linux. Comprueba en cada inicio, con un límite de 4 segundos, y cada seis horas. Instala una actualización encontrada en una pequeña ventana «Updating Draggy» y se reinicia. Un resultado tardío se instala al cerrar o desde un aviso de reinicio que puedes descartar. Ya no existe un ajuste de actualizaciones.
- macOS descarga él mismo el zip, comprueba su SHA-256 y cambia el paquete de la aplicación al salir de Draggy. Si la carpeta no se puede escribir, abre la página de la versión.
- Linux descarga y verifica la actualización en segundo plano, y luego instala el .deb o el .rpm con pkexec desde el aviso de reinicio. Flatpak no hace nada. Sin pkexec, abre la página de la versión.
- Las versiones incluyen un archivo SHA256SUMS.txt.
- Cada llamada a herramienta se muestra en vivo en el chat: su nombre y sus argumentos aparecen mientras el modelo los escribe, y sus pasos se quedan con el chat al reabrirlo.
- Las llamadas a herramientas de solo lectura se ejecutan en paralelo.
- Deep research, Fact check, News brief y Trend scan leen fuentes, las guardan en una biblioteca de investigación y las citan en la respuesta.
- Los turnos del asistente se han rediseñado: el trabajo de un turno se pliega en un único resumen. Los paneles de diferencias, el historial y el grafo de git se han rehecho en todas las plataformas.
- El ruso sustituye al chino como idioma de la interfaz. Las pantallas de la aplicación están en inglés, francés, español y ruso.
- Las tarjetas gráficas AMD usan automáticamente la versión ROCm de llama.cpp cuando se publica. No hay ningún ajuste para ello.

### Correcciones

- Se ha eliminado el proveedor de cuenta Gemini.

## Números de versión

Una release tiene un número de compilación y una versión. La compilación 11 es la versión 3.0.11 y lleva la etiqueta `b-11` en GitHub. Una compilación hecha desde el código fuente tiene la versión 3.0.0, que Draggy muestra como compilación de desarrollo. Esa versión nunca se publica.

Desde la compilación 19, el nombre del instalador de Windows lleva la versión, como `draggy_3.0.19_setup.exe`.

## Obtener una versión nueva

Draggy se actualiza solo en Windows, macOS y Linux. [Instalación](doc:installation#updates) da los detalles.
