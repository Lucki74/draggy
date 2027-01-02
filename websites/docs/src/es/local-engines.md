---
title: "Motores locales"
description: "El motor de Draggy, colibri y los servidores locales que Draggy puede usar."
section: providers
---

## En este ordenador

El motor de Draggy va primero, con los modelos que descargaste en `Ajustes → Modelos`. Debajo están los servidores locales que Draggy conoce: [colibri](doc:glossary#colibri), Ollama, LM Studio, llama.cpp server, vLLM, SGLang, Jan, LocalAI, KoboldCpp, text-generation-webui, GPT4All, llamafile y Lemonade.

> [!NOTE]
> El motor colibri sirve para modelos grandes de mezcla de expertos que no caben en memoria. Lee partes del modelo desde el disco sobre la marcha, así que es lento.

Arranca el servidor y pulsa **Buscar**. Draggy pregunta al sistema qué puertos están abiertos en este ordenador y muestra los servidores que responden con una lista de modelos. Omite los puertos de bases de datos, impresoras y otros programas que no son servidores de modelos. Un servidor que pide una clave API también aparece, e introduces la clave al añadirlo. Uno que Draggy no sabe nombrar aparece como **OpenAI-compatible server**: añádelo solo si sabes qué programa es. Para un servidor en otra máquina, indica su **Dirección** en **Avanzado**. Algunos servidores comparten un puerto predeterminado (colibri, vLLM y Lemonade en el 8000; llama.cpp, LocalAI y llamafile en el 8080), así que un escaneo puede listar el equivocado.

## API local

Draggy también puede servir sus propios modelos a otros programas. Está desactivada por defecto, escucha en `127.0.0.1:11500`, habla los formatos de OpenAI, Anthropic y Ollama, necesita una clave y atiende dos solicitudes a la vez de forma predeterminada. Está en `Ajustes → API`.
