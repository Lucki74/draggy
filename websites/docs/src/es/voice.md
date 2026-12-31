---
title: "Modo de voz"
description: "Háblale, y deja que responda en voz alta."
section: use
---

**Hablar** en la barra lateral de Chat es una conversación hablada, no un dictado. Escucha de forma continua, detecta cuándo has terminado, responde en voz alta y te deja interrumpir.

Usa auriculares, para que el micrófono no capte su propia voz.

![El modo de voz de Draggy, esperando para empezar a escuchar.](shot:app-talk)

## Teclas

| Tecla | Acción |
| --- | --- |
| `Esc` | Terminar la conversación |
| `Espacio` | Silenciar o activar el micrófono. Con **Pulsar para hablar**, mantenla pulsada mientras hablas |

Usa los botones de la pantalla Hablar para saltar la respuesta o mostrar la transcripción.

## Voces

**Básica** usa las voces que proporciona tu sistema operativo. **Natural** es una voz neuronal que se ejecuta en tu equipo. Se descarga de Hugging Face la primera vez y habla inglés, francés, español y ruso. La velocidad tiene cuatro pasos: 0,9x, 1x, 1,1x y 1,25x.

En inglés, **Natural** usa un paquete de voz de unos 630 MB. Hablar te pregunta antes de descargarlo y comprueba cada archivo. Tienes siete voces y puedes cambiar de voz mientras hablas. El micrófono funciona en manos libres salvo que elijas **Pulsar para hablar**, en la pantalla Hablar o en los ajustes de Hablar.

**Nube** envía el texto de la respuesta, y no tu voz, a OpenAI o Google Gemini, para que la voz de ese proveedor pueda leerla. Aceptas cada proveedor antes. Si una voz en la nube falla a mitad de respuesta, una voz local termina la respuesta. En los ajustes de Hablar eliges el modelo y el nombre de la voz en la nube.

La escucha se ejecuta en tu equipo. En inglés, el paquete de voz escucha con Cohere Transcribe Nano, y las demás voces usan Moonshine base. Los otros idiomas usan Whisper base. Tu audio no se sube.

## Leer en voz alta

Cada respuesta tiene un botón **Leer en voz alta** y otro **Guardar como audio**. En la página Archivos creados, la vista previa de un archivo Markdown, de texto o Word también los tiene. Los bloques de código no se leen.

**Leer en voz alta** usa la voz **Natural** si la has elegido y, si no, la voz de tu sistema, también cuando Hablar está en **Nube**.

**Guardar como audio** escribe un archivo WAV con la voz Natural, así que aparece cuando la aplicación está en inglés, francés, español o ruso. Una grabación puede durar unos 19 minutos. El primer uso de la voz Natural aquí la descarga de Hugging Face. En inglés es una descarga distinta del paquete de voz que usa Hablar.

## Cuando algo sale mal

- **Se interrumpe solo.** Su propia voz llega al micrófono. Usa auriculares. En inglés, Draggy se da cuenta y termina su respuesta. Si vuelve a pasar, ya no puedes hablar por encima hasta que abras Hablar de nuevo.
- **Va lento.** La pantalla Hablar muestra el tiempo de respuesta en milisegundos. Si se mantiene alto, prueba con un modelo de voz más pequeño.
- **«Detección básica».** El detector de voz neuronal no se cargó, y se usa uno más sencillo.
