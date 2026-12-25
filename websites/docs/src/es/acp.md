---
title: "Editores (ACP)"
description: "Usar el agente de Draggy dentro de Zed u otro editor con draggy acp: instalación, conexión a un modelo, opciones, modos de permiso, el sandbox y las herramientas."
section: reference
---

`draggy acp` pone el agente de código de Draggy al servicio de un editor como Zed mediante el [Agent Client Protocol](https://agentclientprotocol.com) (ACP). El editor inicia `draggy acp`, le envía mensajes JSON-RPC 2.0 por la entrada estándar y lee las respuestas en la salida estándar. Draggy habla la versión 1 de ACP, así que un editor que solo hable una versión posterior no se conectará.

El editor envía las peticiones y la carpeta del proyecto de cada sesión, y muestra las preguntas de permiso de Draggy. `draggy acp` no recibe ninguna petición propia.

- `draggy acp --setup` elige cómo llegar a un modelo, lo guarda y termina.
- `draggy --help` muestra las opciones y las herramientas.
- `draggy --version` muestra el número de build, como `draggy build N`.

## Instalación

> [!PLATFORMS]
> - Windows: Descarga `draggy-acp-windows-x86_64.zip` de la [página de Releases](https://github.com/Lucki74/draggy/releases/latest) y descomprime `draggy.exe` en una carpeta de tu `Path`, o indica a tu editor su ruta completa. Está enlazado con una biblioteca de C estática, así que no necesita el runtime de Visual C++. El instalador de Draggy no instala `draggy.exe` ni cambia tu `Path`; una actualización quita la copia que una build anterior dejó en la carpeta `bin`.
> - macOS: Descarga `draggy-acp-darwin-aarch64.tar.gz` de la [página de Releases](https://github.com/Lucki74/draggy/releases/latest). Contiene un solo programa `draggy` para Apple silicon, firmado ad hoc. Si tienes Draggy instalado, también puedes pulsar Instalar junto a Herramienta de línea de comandos en `Ajustes → General`. macOS te pide la contraseña y después `/usr/local/bin/draggy` apunta a la herramienta dentro de Draggy.app.
> - Linux: El .deb y el .rpm instalan `/usr/bin/draggy`. Con el AppImage, pulsa Instalar junto a Herramienta de línea de comandos en `Ajustes → General`: Draggy crea el enlace `~/.local/bin/draggy` al AppImage y te avisa cuando `~/.local/bin` no está en tu `PATH`. En otros sistemas, descarga `draggy-acp-linux-x86_64.tar.gz` de la [página de Releases](https://github.com/Lucki74/draggy/releases/latest).

Cada archivo contiene solo el programa `draggy`. `SHA256SUMS.txt`, en la misma release, lista el SHA-256 de cada archivo, para que compruebes la descarga antes de ejecutarla.

## Usar Draggy en Zed

Añade Draggy como agente personalizado en el `settings.json` de Zed y elígelo en el menú de nuevo hilo del panel del agente:

```json
{
  "agent_servers": {
    "Draggy": {
      "type": "custom",
      "command": "draggy",
      "args": ["acp"]
    }
  }
}
```

Sin opciones, Draggy usa lo que guardó `draggy acp --setup`, o la app de Draggy que esté abierta (ver más abajo). Para indicar un proveedor y un modelo, añádelos a `args`:

```json
{
  "agent_servers": {
    "Draggy": {
      "type": "custom",
      "command": "draggy",
      "args": ["acp", "-p", "openai", "-m", "gpt-4.1"],
      "env": { "OPENAI_API_KEY": "sk-..." }
    }
  }
}
```

Cuando el editor indica que puede ejecutar una configuración en una terminal, Draggy ofrece un método de inicio de sesión, `draggy-setup`. Si todavía no se puede llegar a ningún modelo, la sesión responde con el error de ACP `AUTH_REQUIRED` (`-32000`), y el editor puede ejecutar `draggy acp --setup` en una terminal con las mismas opciones y volver a intentarlo.

## Conectar con un modelo

`draggy acp --setup` hace una pregunta cada vez en la terminal: usar la app de Draggy o un proveedor. Para un proveedor pregunta cuál, su dirección cuando no tiene una, su clave de API y el modelo. Guarda la elección en `acp.json`, en la carpeta de datos de Draggy, y la clave, cifrada, en el almacén de claves de la app (`secrets.bin`), de modo que la app y `draggy acp` la comparten. Nunca muestra la clave.

Cada sesión elige su modelo en este orden:

1. `--provider` y `--model` en la línea de comandos. El modelo también puede venir de `DRAGGY_MODEL`.
2. El proveedor y el modelo de `acp.json`.
3. La API local de la app de Draggy que esté abierta.

`--provider` acepta un proveedor del catálogo de Draggy, como `openai` o `anthropic`, o uno que hayas añadido en la app. `--provider app` pide expresamente la app abierta. Draggy habla con proveedores que usan una clave de API o un servidor local. Los proveedores en los que inicias sesión con un plan, como ChatGPT o Claude, se rechazan aquí.

La clave de API sale de la primera de estas fuentes que tenga una:

1. `DRAGGY_API_KEY`.
2. La variable propia del proveedor, `<PROVIDER>_API_KEY`, como `OPENAI_API_KEY`.
3. Las claves guardadas en la app de Draggy o por `draggy acp --setup`.

Un servidor local como Ollama no necesita clave.

Para usar los modelos de la app, activa **Servir una API compatible con OpenAI en este equipo** en `Ajustes → API`. Draggy habla entonces con `http://127.0.0.1:11500/v1`, o con el puerto que hayas puesto allí, con la clave que guardó la app. Sin `--model` usa el **Modelo predeterminado** de la app o, si no hay, un modelo local de los que lista. Con **Listar modelos en la nube** activado, la app también lista los modelos de los proveedores que conectaste en ella, planes de ChatGPT y Claude incluidos, y `draggy acp` puede usarlos a través de la app.

## Opciones

| Opción | Qué hace | Por defecto |
| --- | --- | --- |
| `-p`, `--provider <id>` | Un proveedor del catálogo, uno añadido en la app, o `app` | `acp.json`, si no la app |
| `-m`, `--model <id>` | Id del modelo, o define `DRAGGY_MODEL` | `acp.json`, si no el de la app |
| `--base-url <url>` | La dirección del proveedor, necesaria para `custom`. Requiere `--provider` | la del proveedor |
| `--tools <list>` | `all`, `none`, o nombres de herramientas integradas separados por comas | `all` |
| `--mode <mode>` | `plan`, `ask`, `accept-edits`, `turbo` o `yolo` | `ask` |
| `--network` | Deja que los comandos de la VM del sandbox lleguen a internet público a través de un proxy | desactivado |
| `--max-turns <n>` | Máximo de peticiones al modelo por cada petición del editor | |
| `--system <text>` | Instrucciones extra, que se suman a las de Draggy | |
| `--recipe <file>` | Arranca desde un archivo `.draggy-recipe`: su prompt, modo y servidores MCP | |
| `--recipe-value <name=value>` | Un valor para el prompt de la receta, una vez por cada valor | |
| `--recipe-servers` | Arranca también los servidores MCP de la receta, con las variables que nombran tomadas de esta terminal | |
| `--max-tokens <n>` | Limita la longitud de cada respuesta | |
| `--temperature <x>` | Temperatura de muestreo, de 0 a 2 | |
| `--timeout <secs>` | Detiene cada petición tras este tiempo | 600 |
| `--setup` | Elige la app de Draggy o un proveedor, guarda su clave de API y termina | |
| `-h`, `--help` | Muestra la ayuda | |
| `-V`, `--version` | Muestra el número de build | |

`--tools` solo filtra las herramientas propias de Draggy. Las herramientas de los servidores MCP del editor siempre se ofrecen.

## Modos de permiso

Los modos son los mismos que los [permisos](doc:permissions) de la app, salvo que `yolo` sigue usando el entorno aislado, y el editor puede cambiar de uno a otro durante una sesión (`session/set_mode`).

- `plan` lee el proyecto y no cambia nada.
- `ask` pregunta antes de cada edición y cada comando. Es el modo por defecto.
- `accept-edits` edita sin preguntar y pregunta antes de los comandos.
- `turbo` edita el proyecto y ejecuta comandos en el sandbox sin preguntar. Pregunta antes de cualquier cosa fuera de ellos.
- `yolo` no pregunta nada.

Una pregunta ofrece **Allow once** y **Reject**. Para un archivo dentro de la carpeta del proyecto también ofrece **Always allow this path in this session**. Las reglas **No permitir nunca** que guardaste en la app para todos los proyectos también se aplican aquí.

Tus [ganchos](doc:permissions) también se ejecutan aquí: los que añadiste en la aplicación, y los del archivo `.draggy/hooks.json` del proyecto mientras su texto sea el que aprobaste en la aplicación. Draggy omite un archivo en el que no has confiado y te avisa.

> [!IMPORTANT]
> En todos los modos, `yolo` incluido, los comandos se ejecutan en la VM del sandbox cuando está configurada. Sin sandbox, cada comando te pregunta primero, uno a uno, en todos los modos excepto `plan`.

## El sandbox de comandos

`draggy acp` usa el mismo sandbox que la app, en la misma carpeta de datos. Configúralo una vez en la app de Draggy; `draggy acp` no lo descarga. Arranca el nivel que elegiste en la app (Mínimo, Estándar o Completo) y le dice al modelo qué herramientas trae. La documentación de Draggy está montada dentro en solo lectura.

- Linux y Mac con Apple silicon: los comandos se ejecutan en una VM Debian que solo ve la carpeta del proyecto. Draggy busca el lanzador `draggy-sandbox` junto a `draggy`, en la app con la que viene o en una app de Draggy instalada, o donde indique `DRAGGY_SANDBOX_LAUNCHER`. En Linux, libkrun sale de la carpeta `krun` junto al lanzador, o de la carpeta que indique `DRAGGY_KRUN_LIB_DIR`. Hasta que el sandbox esté listo, los comandos se ejecutan en tu equipo, con tu usuario, después de que permitas cada uno.
- Windows: los comandos se ejecutan en un contenedor de WSL que solo ve la carpeta del proyecto. Hasta que esté configurado, `run_command` no se ofrece, porque en Windows `draggy acp` no tiene shell propia.

Cuando los comandos no van al sandbox, Draggy explica por qué al empezar la sesión.

Los comandos de la VM no tienen red salvo que pases `--network`. Con esa opción llegan a internet público solo a través de un proxy que Draggy ejecuta en tu equipo, y solo a los puertos 80 y 443. Con `--network` y sin un sandbox listo, la sesión no arranca.

`DRAGGY_API_KEY` y la variable de clave del proveedor nunca se pasan a comandos ni a servidores MCP de tu equipo. Si un comando de la VM crea un repositorio git, o cambia la configuración, los hooks o los atributos de uno, Draggy indica su ruta en un aviso y lo deja donde está, porque un editor o una terminal que ejecute git allí podría ejecutar lo que contiene.

## Herramientas integradas

| Grupo | Herramientas |
| --- | --- |
| Archivos y documentos | `read_file`, `write_file`, `edit_file`, `create_file` |
| Comandos | `run_command` y, solo en tu equipo, las tareas en segundo plano `task_output`, `task_list`, `task_stop`, `task_wait` y `task_input` |
| Git, solo lectura | `git_status`, `git_diff` |
| Web | `search_web`, `read_url` |
| Plan | `update_plan` |
| Skills | `use_skill`, cuando tienes skills instaladas |
| Vídeo | `video_info`, `video_view`, `video_frame`, cuando `ffmpeg` y `ffprobe` están junto a `draggy` o en tu `PATH` |

Cuando el editor indica que puede leer y escribir archivos (`fs.readTextFile` y `fs.writeTextFile`), las herramientas de archivos pasan por el editor, así que ven los cambios sin guardar y el editor guarda el resultado. Si no, trabajan sobre el disco.

`search_web` no necesita clave de API de búsqueda. Igual que la búsqueda web **Automático** de la app, consulta varios buscadores, unos pocos a la vez, hasta que una tanda encuentra resultados.

La memoria, el navegador interactivo y la generación de imágenes son solo de la app, y `draggy acp` no los ofrece.

## Sesiones y peticiones

- El menú de modelos del editor lista el modelo elegido y los demás que Draggy conoce para ese proveedor. Un modelo que elijas (`session/set_model`) se aplica desde la siguiente petición.
- Después de cada petición, Draggy guarda la sesión en la carpeta `acp-sessions` de su carpeta de datos, una base de datos aparte de los chats de la app. El editor puede volver a abrirla más tarde (`session/load`), con su conversación y su modo.
- Las imágenes van al modelo con la petición: PNG, JPEG, WebP y GIF, hasta 20 MiB cada una y 10 por petición.
- También van hasta 64 archivos mencionados con `@`. Un archivo de texto de más de 256 KiB se corta, y se le dice al modelo que lea el resto.
- Detener la respuesta en el editor (`session/cancel`) cancela el turno, incluida una pregunta de permiso que siga abierta.

## Servidores MCP y terminales del editor

Los servidores MCP que el editor pasa con una sesión arrancan con ella y se detienen cuando Draggy termina, y sus herramientas se suman a las de Draggy.

- Los servidores locales (`stdio`) se ejecutan como programas en la carpeta del proyecto, sin las variables de clave de API.
- Los servidores remotos por `http` en streaming reciben las cabeceras que indica el editor.
- Draggy no se fía de que un servidor diga que una herramienta solo lee, así que esa llamada se trata como una que cambia cosas.
- Los servidores que usan `sse` se omiten, y Draggy dice cuáles no arrancaron.

Cuando el editor ofrece terminales (`clientCapabilities.terminal`), un comando que se ejecuta en tu equipo, fuera de la VM, se ejecuta en una de las terminales del editor cuando lo permites, para que lo veas allí. Su salida se limita a 128 KiB. Los comandos de la VM del sandbox se quedan en la VM, y su salida vuelve como texto.

## Todavía no compatible

- Audio en las peticiones.
- Servidores MCP por SSE.
- Las llamadas a herramientas de peticiones anteriores en una sesión que el editor vuelve a abrir. Solo ve las peticiones y respuestas anteriores, así que el modelo vuelve a leer un archivo cuando lo necesita.
- Iniciar sesión directamente en ChatGPT o Claude. Úsalos a través de la app de Draggy abierta.
