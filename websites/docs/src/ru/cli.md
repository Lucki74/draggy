---
title: "Командная строка"
description: "Запуск агента из терминала или скрипта через draggy run: флаги, коды выхода и события stream-json."
section: reference
---

`draggy run` запускает агента с одним запросом в папке проекта, с инструментами для файлов, командами и git только для чтения, и выводит ответ. Он обращается к провайдеру из встроенного каталога с ключом из переменных окружения. Он не читает ключи, сохранённые в приложении, и ничего не пишет в его папку данных.

```bash
draggy run -p openai -m gpt-4.1 "Fix the failing test in src/parse.rs"
draggy run -p custom --base-url http://127.0.0.1:8080/v1 -m my-model --output stream-json - < prompt.txt
```

Передайте `-` вместо запроса, чтобы прочитать его из стандартного ввода. Ключ берётся из `DRAGGY_API_KEY` или из переменной самого провайдера, например `OPENAI_API_KEY`. Локальному провайдеру вроде Ollama ключ не нужен.

## Флаги

| Флаг | Что делает | По умолчанию |
| --- | --- | --- |
| `-p`, `--provider <id>` | Id провайдера в каталоге | `ollama` |
| `-m`, `--model <id>` | Id модели, или задайте `DRAGGY_MODEL` | нет |
| `--base-url <url>` | Адрес провайдера, нужен для `custom` | из каталога |
| `--cwd <dir>` | Папка проекта, в которой работают инструменты | текущая папка |
| `--tools <list>` | `all`, `none` или имена инструментов через запятую | `all` |
| `--mode <mode>` | `plan`, `ask`, `accept-edits` или `yolo` | `ask` |
| `--max-turns <n>` | Наибольшее число запросов к модели за один запуск | |
| `--output <format>` | `text`, `json` или `stream-json` | `text` |
| `--json` | То же, что `--output json` | |
| `--system <text>` | Дополнительные инструкции, к инструкциям Draggy | |
| `--max-tokens <n>` | Ограничивает длину каждого ответа | |
| `--temperature <x>` | Температура выборки, от 0 до 2 | |
| `--timeout <secs>` | Останавливает весь запуск через это время | 600 |

Инструменты: `read_file`, `write_file`, `edit_file`, `run_command`, `git_status` и `git_diff`, с теми же описаниями, что приложение даёт модели. В Windows `run_command` пока нет: `--tools all` его не включает, а если назвать его явно, это ошибка использования.

## Режимы

Режимы совпадают с [разрешениями](doc:permissions) приложения с одним отличием: режима Турбо нет, и `--mode turbo` отклоняется.

- `plan` (**Только план**) читает и отклоняет всё остальное.
- `ask` (**Сначала спрашивать**) спрашивает перед каждой правкой и каждой командой.
- `accept-edits` (**Принимать правки**) вносит правки и спрашивает перед командами.
- `yolo` (**YOLO**) ни о чём не спрашивает.

Вопрос задаётся в терминале: `y` разрешает вызов один раз, `a` разрешает тот же путь до конца запуска, любой другой ответ его отклоняет. О команде спрашивают каждый раз: в её вопросе есть только `y` и «нет». Если стандартный ввод не терминал, как в конвейере или скрипте, вызов, для которого нужен вопрос, отклоняется, и модель узнаёт причину.

> [!WARNING]
> Команды пока не работают в изолированной среде. В Linux и macOS `run_command` запускает их прямо на вашем компьютере, с вашими правами. В Windows он пока недоступен. В `ask` и `accept-edits` Draggy спрашивает вас перед каждой, а `yolo` запускает их без вопросов. Модель знает, что её команды не изолированы. `DRAGGY_API_KEY` и переменная ключа провайдера, например `OPENAI_API_KEY`, командам не передаются; остальные переменные передаются как есть.

## Коды выхода

| Код | Значение |
| --- | --- |
| 0 | Готово |
| 1 | Сбой провайдера или сети, или закрыт стандартный вывод |
| 2 | Ошибка использования: неверный флаг, неизвестный провайдер, нет ключа |
| 3 | Досрочная остановка: последний ответ упёрся в ограничение длины |
| 4 | Истекло время (`--timeout`) |
| 5 | Достигнут `--max-turns` |
| 130 | Отменено через <kbd>Ctrl</kbd>+<kbd>C</kbd> |

Сбой инструмента не меняет код выхода. Модель читает ошибку и продолжает.

## Вывод

`text` выводит ответ по мере поступления, а имя каждого инструмента в поток ошибок. `json` выводит один объект в конце запуска: событие `result`, описанное ниже. `stream-json` выводит по одному объекту JSON в строке, от `start` до `result`.

## События stream-json

Это версия схемы 1. Версия указана в строке `start` и растёт всякий раз, когда поле меняет смысл или исчезает. У каждого события есть `type`. Draggy не копирует запрос и ключ в поток; то, что прочитал инструмент или написала модель, передаётся как есть.

| `type` | Поля |
| --- | --- |
| `start` | `version`, `provider`, `model`, `mode`, `cwd`, `tools` |
| `message_delta` | `text`: следующий фрагмент ответа |
| `reasoning_delta` | `text`: следующий фрагмент рассуждений модели |
| `tool_call` | `id`, `name`, `arguments` |
| `permission_request` | `tool`, `target`, `reason`, `decision` (`allow_once`, `allow_for_run` или `deny`) |
| `tool_result` | `id`, `name`, `output`: то, что модель получает обратно, включая отказы |
| `result` | `stop_reason`, `exit_code`, `turns`, `usage`, `cost`, `text`, а также `error` или `notice`, если они есть |

`stop_reason` принимает значения `done`, `failed`, `length`, `timeout`, `max_turns` и `cancelled`, по кодам выхода. `turns` считает запросы к модели. `usage` суммирует все запросы: токены `input`, `output`, `reasoning`, `cache_read` и `cache_write`, каждый учтён один раз. Если провайдер не даёт разбивку, рассуждения считаются как `output`. `cost` содержит `micros` (миллионные доли доллара), `currency` и `source`, равный `table`, `reported` или `estimated`. Цена берётся из тарифной таблицы, которая поставляется с Draggy, а `cost` равен `null`, если цена неизвестна, например для локального сервера или модели, которой нет в таблице. `notice` объясняет пустой или обрезанный ответ, например если модель потратила весь бюджет на рассуждения.

```json
{"type":"start","version":1,"provider":"custom","model":"my-model","mode":"ask","cwd":"/home/me/project","tools":["read_file","write_file","edit_file","run_command","git_status","git_diff"]}
{"type":"tool_call","id":"call_0","name":"write_file","arguments":{"path":"out.txt","content":"x"}}
{"type":"permission_request","tool":"write_file","target":"out.txt","reason":"This changes something outside Draggy, so the user is asked first.","decision":"deny"}
{"type":"tool_result","id":"call_0","name":"write_file","output":"TOOL RESULT (write_file): Not allowed. This changes something outside Draggy, so the user is asked first."}
{"type":"message_delta","text":"I was not allowed to write the file."}
{"type":"result","stop_reason":"done","exit_code":0,"turns":2,"usage":{"input":200,"output":20,"reasoning":0,"cache_read":0,"cache_write":0},"cost":null,"text":"I was not allowed to write the file."}
```
