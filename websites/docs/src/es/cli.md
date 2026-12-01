---
title: "Línea de comandos"
description: "Ejecutar el agente desde una terminal o un script con draggy run: opciones, códigos de salida y eventos stream-json."
section: reference
---

`draggy run` ejecuta el agente con una sola petición en una carpeta de proyecto, con las herramientas de archivos, los comandos y git de solo lectura, y muestra la respuesta. Habla con un proveedor del catálogo incluido usando una clave del entorno. No lee las claves guardadas en la aplicación ni escribe nada en su carpeta de datos.

```bash
draggy run -p openai -m gpt-4.1 "Fix the failing test in src/parse.rs"
draggy run -p custom --base-url http://127.0.0.1:8080/v1 -m my-model --output stream-json - < prompt.txt
```

Usa `-` como petición para leerla de la entrada estándar. La clave sale de `DRAGGY_API_KEY`, o de la variable propia del proveedor, como `OPENAI_API_KEY`. Un proveedor local como Ollama no necesita ninguna.

## Opciones

| Opción | Qué hace | Por defecto |
| --- | --- | --- |
| `-p`, `--provider <id>` | Id del proveedor en el catálogo | `ollama` |
| `-m`, `--model <id>` | Id del modelo, o define `DRAGGY_MODEL` | ninguno |
| `--base-url <url>` | La dirección del proveedor, necesaria para `custom` | la del catálogo |
| `--cwd <dir>` | La carpeta de proyecto en la que trabajan las herramientas | la carpeta actual |
| `--tools <list>` | `all`, `none`, o nombres de herramientas separados por comas | `all` |
| `--mode <mode>` | `plan`, `ask`, `accept-edits` o `yolo` | `ask` |
| `--max-turns <n>` | Máximo de peticiones al modelo en una ejecución | |
| `--output <format>` | `text`, `json` o `stream-json` | `text` |
| `--json` | Igual que `--output json` | |
| `--system <text>` | Instrucciones extra, que se suman a las de Draggy | |
| `--max-tokens <n>` | Limita la longitud de cada respuesta | |
| `--temperature <x>` | Temperatura de muestreo, de 0 a 2 | |
| `--timeout <secs>` | Detiene toda la ejecución pasado este tiempo | 600 |

Las herramientas son `read_file`, `write_file`, `edit_file`, `run_command`, `git_status` y `git_diff`, con las mismas descripciones que la aplicación da al modelo. En Windows todavía no hay `run_command`: `--tools all` lo deja fuera, y nombrarlo es un error de uso.

## Modos

Los modos siguen los [permisos](doc:permissions) de la aplicación, con una diferencia: no hay Turbo, y `--mode turbo` se rechaza.

- `plan` (**Solo planificar**) lee y rechaza todo lo demás.
- `ask` (**Preguntar antes**) pregunta antes de cada edición y de cada comando.
- `accept-edits` (**Aceptar cambios**) hace las ediciones y pregunta antes de los comandos.
- `yolo` (**YOLO**) no pregunta nada.

La pregunta aparece en la terminal: `y` permite la llamada una vez, `a` permite la misma ruta durante el resto de la ejecución y cualquier otra respuesta la rechaza. Por cada comando se pregunta siempre: su pregunta solo ofrece `y` y no. Cuando la entrada estándar no es una terminal, como en una tubería o un script, una llamada que necesita preguntar se rechaza y el modelo recibe el motivo.

> [!WARNING]
> Los comandos todavía no se ejecutan en un entorno aislado. En Linux y macOS, `run_command` los ejecuta directamente en tu ordenador, con tus permisos. En Windows todavía no está disponible. En `ask` y `accept-edits` se te pregunta antes de cada uno, y `yolo` los ejecuta sin preguntar. El modelo sabe que sus comandos no pasan por un entorno aislado. `DRAGGY_API_KEY` y la variable de clave del proveedor, como `OPENAI_API_KEY`, no se pasan a los comandos; las demás variables pasan tal cual.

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

Esta es la versión 1 del esquema. La versión va en la línea `start` y sube cada vez que un campo cambia de sentido o desaparece. Cada evento tiene un `type`. Draggy no copia la petición ni la clave en el flujo; lo que lee una herramienta o escribe el modelo pasa tal cual.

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
