---
title: "Línea de comandos"
description: "Ejecutar el agente desde una terminal o un script con draggy run: opciones, códigos de salida y eventos stream-json. Ofrecerlo a un editor con draggy acp."
section: reference
---

`draggy run` ejecuta el agente con una sola petición en una carpeta de proyecto, con las herramientas de archivos, los comandos y git de solo lectura, y muestra la respuesta. Habla con un proveedor del catálogo incluido usando una clave del entorno. No lee las claves guardadas en la aplicación ni escribe nada en su carpeta de datos.

```bash
draggy run -p openai -m gpt-4.1 "Fix the failing test in src/parse.rs"
draggy run -p custom --base-url http://127.0.0.1:8080/v1 -m my-model --output stream-json - < prompt.txt
```

Usa `-` como petición para leerla de la entrada estándar. La clave sale de `DRAGGY_API_KEY`, o de la variable propia del proveedor, como `OPENAI_API_KEY`. Un proveedor local como Ollama no necesita ninguna.

## Cómo conseguir `draggy`

Los instaladores ponen `draggy` en tu equipo junto con la aplicación, y al actualizar Draggy se actualiza también. `draggy --version` muestra el mismo número de compilación que la aplicación, por ejemplo `draggy build 19`. Una compilación hecha desde el código fuente muestra `draggy dev build`.

> [!PLATFORMS]
> - Windows: El instalador pone `draggy.exe` en `%LOCALAPPDATA%\Draggy\bin` y añade esa carpeta a tu PATH de usuario. Abre una terminal nueva y ejecuta `draggy --version`. Si desinstalas Draggy, la carpeta sale de tu PATH.
> - macOS: En **Ajustes > General**, elige **Instalar** junto a **Herramienta de línea de comandos**. macOS te pide la contraseña y después `draggy` funciona en cualquier terminal nueva. Esto pone en `/usr/local/bin` un enlace al programa que está dentro de la aplicación, así que sigue funcionando después de las actualizaciones. Mueve Draggy a Aplicaciones antes de instalarlo, y elige **Quitar** en el mismo sitio antes de borrar Draggy. También puedes crear el enlace a mano con `sudo mkdir -p /usr/local/bin && sudo ln -sf /Applications/Draggy.app/Contents/MacOS/draggy /usr/local/bin/draggy` y quitarlo con `sudo rm /usr/local/bin/draggy`. Si macOS bloquea `draggy` la primera vez, ejecuta el comando `xattr` de [Instalación](doc:installation).
> - Linux: Los paquetes .deb y .rpm instalan `draggy` en `/usr/bin`, así que funciona en cualquier terminal. La AppImage trae el mismo comando dentro; para poner `draggy` en tu PATH, abre **Ajustes > General** y elige **Instalar** junto a **Herramienta de línea de comandos**. Eso crea `~/.local/bin/draggy` como enlace al archivo de la AppImage, sin contraseña. `~/.local/bin` está en PATH por defecto en Fedora. En Ubuntu, `~/.profile` sólo lo añade si la carpeta existía al iniciar sesión, por lo que puede hacer falta cerrar sesión y volver a entrar tras la primera instalación. A mano: `mkdir -p ~/.local/bin && ln -sf "$APPIMAGE" ~/.local/bin/draggy` (desde la AppImage) o `ln -sf /ruta/a/Draggy.AppImage ~/.local/bin/draggy`, y `rm ~/.local/bin/draggy` para quitarlo.

## Opciones

| Opción | Qué hace | Por defecto |
| --- | --- | --- |
| `-p`, `--provider <id>` | Id del proveedor en el catálogo | `ollama` |
| `-m`, `--model <id>` | Id del modelo, o define `DRAGGY_MODEL` | ninguno |
| `--base-url <url>` | La dirección del proveedor, necesaria para `custom` | la del catálogo |
| `--cwd <dir>` | La carpeta de proyecto en la que trabajan las herramientas | la carpeta actual |
| `--tools <list>` | `all`, `none`, o nombres de herramientas separados por comas | `all` |
| `--mode <mode>` | `plan`, `ask`, `accept-edits` o `yolo` | `ask` |
| `--network` | Deja que los comandos de la VM aislada accedan a internet a través de un proxy. No hace nada con `--mode yolo` | desactivado |
| `--max-turns <n>` | Máximo de peticiones al modelo en una ejecución | |
| `--output <format>` | `text`, `json` o `stream-json` | `text` |
| `--json` | Igual que `--output json` | |
| `--system <text>` | Instrucciones extra, que se suman a las de Draggy | |
| `--max-tokens <n>` | Limita la longitud de cada respuesta | |
| `--temperature <x>` | Temperatura de muestreo, de 0 a 2 | |
| `--timeout <secs>` | Detiene toda la ejecución pasado este tiempo | 600 |

Las herramientas son `read_file`, `write_file`, `edit_file`, `run_command`, `git_status` y `git_diff`, con las mismas descripciones que la aplicación da al modelo. En Windows la CLI solo ejecuta comandos en el entorno aislado: mientras no esté preparado, y en `yolo`, `draggy run` deja fuera `run_command` y te dice por qué.

## Modos

Los modos siguen los [permisos](doc:permissions) de la aplicación, con una diferencia: no hay Turbo, y `--mode turbo` se rechaza.

- `plan` (**Solo planificar**) lee y rechaza todo lo demás.
- `ask` (**Preguntar antes**) pregunta antes de cada edición y de cada comando.
- `accept-edits` (**Aceptar cambios**) hace las ediciones y pregunta antes de los comandos.
- `yolo` (**YOLO**) no pregunta nada y ejecuta los comandos en tu ordenador, no en la VM.

Draggy pregunta en la terminal. `y` permite la llamada una vez, `a` permite la misma ruta durante el resto de la ejecución y cualquier otra respuesta la rechaza. Por un comando pregunta siempre, y no hay `a`. Cuando la entrada estándar no es una terminal, como en una tubería o un script, una llamada que necesita preguntar se rechaza y el modelo recibe el motivo.

> [!WARNING]
> En Linux y en los Mac con Apple silicon, los comandos se ejecutan en una VM Debian que solo ve la carpeta del proyecto, una vez que `draggy sandbox install` la ha preparado (mira más abajo). `yolo` nunca usa la VM: igual que YOLO en la app, ejecuta los comandos directamente en tu ordenador. Mientras la VM no esté preparada, `run_command` los ejecuta directamente en tu ordenador, con tus permisos, y `draggy run` te dice por qué. En Windows se ejecutan en un contenedor WSL que solo ve la carpeta del proyecto; ahí la CLI no tiene un shell propio, así que no ejecuta ninguno hasta que el contenedor esté preparado, ni en `yolo`. En los dos casos, en `ask` y `accept-edits` se te pregunta antes de cada comando, y `yolo` los ejecuta sin preguntar. `DRAGGY_API_KEY` y la variable de clave del proveedor, como `OPENAI_API_KEY`, no se pasan a los comandos que se ejecutan en tu ordenador, y ninguna de tus variables entra en la VM.

## Entorno aislado

`draggy sandbox` te dice dónde se ejecutan los comandos. En Linux, `draggy sandbox install` descarga el disco del invitado (unos 155 MB) de las versiones publicadas de Draggy, compara su SHA-256 con el que Draggy tiene fijado y lo descomprime con `zstd`. Necesita acceso a `/dev/kvm` y libkrun: en la carpeta que indique `DRAGGY_KRUN_LIB_DIR`, en una carpeta `krun` junto a `draggy` o en `/usr/lib/Draggy/sandbox/krun`, donde lo ponen los paquetes .deb y .rpm. En un Mac con Apple silicon, también descarga el kernel y el initramfs del invitado (unos 188 MB en total), comprueba cada uno con su SHA-256 fijado y descomprime el disco por sí mismo, sin `zstd`. Con `--from <dir>` toma los mismos archivos de una carpeta en lugar de descargarlos. La VM guarda sus archivos en la carpeta de datos de Draggy.

En Windows, `draggy sandbox install` primero instala WSL si falta o si es demasiado antiguo para los contenedores. Te pregunta antes: después Windows pide permisos de administrador, y WSL solo funciona cuando Windows se reinicia. Tras reiniciar, vuelve a ejecutar `draggy sandbox install`. Descarga la imagen (unos 155 MB), comprueba su SHA-256 y la importa en tu propia sesión de WSL, así que ejecútalo con tu usuario, no desde una terminal abierta como administrador. `draggy sandbox` te avisa cuando la virtualización está desactivada o la Plataforma de máquina virtual no está activada, porque entonces WSL no puede arrancar.

Cada proyecto tiene su propia VM. Arranca con la ejecución, se detiene tras cinco minutos sin uso y siempre empieza desde un disco limpio: solo duran los cambios en la carpeta del proyecto. La VM no tiene red salvo que pases `--network`. Con esa opción, los comandos solo llegan a internet a través de un proxy que Draggy ejecuta en tu ordenador: solo salen las herramientas que usan las variables `HTTP_PROXY` y `HTTPS_PROXY`, y no se puede llegar a nada de tu red local ni de este ordenador. El proxy solo se conecta a los puertos 80 y 443, así que un remoto de git por SSH no funciona; usa su dirección https. Si un comando de la VM crea un repositorio git, o cambia la configuración, los hooks o los atributos de uno, `draggy run` muestra su ruta en stderr y lo deja donde está: un editor o una terminal que ejecute git ahí podría ejecutar lo que contiene. Si fue la VM la que creó el repositorio, el git de Draggy queda desactivado para ese proyecto hasta que lo borres. La CLI busca el lanzador `draggy-sandbox` donde indique `DRAGGY_SANDBOX_LAUNCHER`, luego junto a `draggy` y luego en `/usr/lib/Draggy/sandbox`, donde lo ponen los paquetes .deb y .rpm.

## Códigos de salida

| Código | Significado |
| --- | --- |
| 0 | Terminado |
| 1 | Falló el proveedor o la red, o se cerró la salida estándar |
| 2 | Uso: una opción incorrecta, un proveedor desconocido, falta la clave |
| 3 | Parada anticipada: la última respuesta llegó al límite de longitud |
| 4 | Se agotó el tiempo (`--timeout`) |
| 5 | Se alcanzó `--max-turns` |
| 130 | Cancelado con <kbd>Ctrl</kbd>+<kbd>C</kbd> |

Una herramienta que falla no cambia el código de salida. El modelo lee el fallo y sigue.

## Salida

`text` muestra la respuesta a medida que llega, y el nombre de cada herramienta en la salida de error. `json` muestra un solo objeto al terminar: el evento `result` de más abajo. `stream-json` muestra un objeto JSON por línea, de `start` a `result`.

## Eventos stream-json

Esta es la versión 1 del esquema. La versión va en la línea `start` y sube cada vez que un campo cambia de sentido o desaparece. Cada evento tiene un `type`. Draggy no copia la petición ni la clave en el flujo. Lo que lee una herramienta o escribe el modelo pasa tal cual.

| `type` | Campos |
| --- | --- |
| `start` | `version`, `provider`, `model`, `mode`, `cwd`, `tools` |
| `message_delta` | `text`: el siguiente trozo de la respuesta |
| `reasoning_delta` | `text`: el siguiente trozo del razonamiento del modelo |
| `tool_call` | `id`, `name`, `arguments` |
| `permission_request` | `tool`, `target`, `reason`, `decision` (`allow_once`, `allow_for_run` o `deny`) |
| `tool_result` | `id`, `name`, `output`: lo que el modelo lee de vuelta, rechazos incluidos |
| `result` | `stop_reason`, `exit_code`, `turns`, `usage`, `cost`, `text`, y `error` o `notice` cuando los hay |

`stop_reason` es `done`, `failed`, `length`, `timeout`, `max_turns` o `cancelled`, igual que los códigos de salida. `turns` cuenta las peticiones al modelo. `usage` suma todas las peticiones: los tokens `input`, `output`, `reasoning`, `cache_read` y `cache_write`, cada uno contado una vez. Un proveedor que no desglosa sus cifras cuenta el razonamiento como `output`. `cost` contiene `micros` (millonésimas de dólar), `currency` y `source`, que es `table`, `reported` o `estimated`. El precio sale de la tarifa que viene con Draggy, y `cost` es `null` cuando el precio no se conoce, como con un servidor local o un modelo que la tarifa no incluye. `notice` explica una respuesta vacía o cortada, como la de un modelo que gastó todo su presupuesto en razonar.

```json
{"type":"start","version":1,"provider":"custom","model":"my-model","mode":"ask","cwd":"/home/me/project","tools":["read_file","write_file","edit_file","run_command","git_status","git_diff"]}
{"type":"tool_call","id":"call_0","name":"write_file","arguments":{"path":"out.txt","content":"x"}}
{"type":"permission_request","tool":"write_file","target":"out.txt","reason":"This changes something outside Draggy, so the user is asked first.","decision":"deny"}
{"type":"tool_result","id":"call_0","name":"write_file","output":"TOOL RESULT (write_file): Not allowed. This changes something outside Draggy, so the user is asked first."}
{"type":"message_delta","text":"I was not allowed to write the file."}
{"type":"result","stop_reason":"done","exit_code":0,"turns":2,"usage":{"input":200,"output":20,"reasoning":0,"cache_read":0,"cache_write":0},"cost":null,"text":"I was not allowed to write the file."}
```

## Editores (ACP)

`draggy acp` pone el mismo agente al servicio de un editor como Zed mediante el [Agent Client Protocol](https://agentclientprotocol.com) (ACP). El editor inicia Draggy, le envía mensajes JSON-RPC por la entrada estándar y lee las respuestas en la salida estándar. Draggy habla la versión 1 de ACP. Un editor que solo hable una versión posterior no se conectará.

Acepta las opciones de `draggy run` que eligen el modelo y el agente: `-p`, `-m`, `--base-url`, `--tools`, `--mode`, `--network`, `--max-turns`, `--system`, `--max-tokens`, `--temperature` y `--timeout`, que aquí limita cada petición. La clave sale de las mismas variables. El editor envía las peticiones y la carpeta del proyecto de cada sesión, así que no hay petición, ni `--cwd`, ni `--output`.

- El modo por defecto es `ask`: cada edición y cada comando se convierte en una pregunta de permiso en el editor. Puedes permitir la llamada una vez o rechazarla. Para las herramientas de archivos también puedes permitir esa ruta durante el resto de la sesión. Por un comando pregunta cada vez.
- Cuando el editor indica que puede leer y escribir archivos, `read_file`, `write_file` y `edit_file` pasan por él: ven los cambios sin guardar y es el editor quien guarda el resultado. Si no, trabajan sobre el disco.
- Detener la respuesta en el editor cancela el turno, incluida una pregunta de permiso que siga abierta.
- Los comandos se ejecutan igual que con `draggy run`: en la VM aislada en Linux y en los Mac con Apple silicon una vez preparada, salvo en `yolo`; si no, directamente en tu ordenador; en Windows, solo en el entorno aislado.

En Zed, añade Draggy como agente personalizado en tu archivo de configuración y luego elígelo en el menú de nuevo hilo del panel del agente:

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

Todavía no se admite: imágenes, audio y archivos incrustados en las peticiones (solo texto y enlaces), cargar o reanudar sesiones anteriores, servidores MCP que envía el editor (se ignoran), los terminales del editor, los modos de sesión ni las llamadas a herramientas de peticiones anteriores. Una nueva petición solo ve las peticiones y respuestas anteriores, así que el modelo vuelve a leer un archivo cuando lo necesita. No se leen las claves guardadas en la aplicación.
