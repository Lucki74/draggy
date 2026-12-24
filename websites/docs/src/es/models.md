---
title: "Elegir un modelo"
description: "Qué modelo cabe en tu tarjeta gráfica."
section: start
---

[Los modelos de embedding](doc:glossary#embedding-model) también aparecen en la lista. Convierten texto en vectores para la biblioteca y no pueden sostener una conversación.

## Explorar y descargar

`Ajustes → Modelos` muestra los 100 modelos GGUF más populares de Hugging Face, con búsqueda. Haz clic en un modelo para desplegar sus variantes de cuantización. Cada una muestra el tamaño de su archivo.

Haz clic en el botón de descarga de una variante. Se descargan dos a la vez y el resto espera en una cola, así que puedes preparar todas las que quieras. El icono de descarga a la derecha de la barra de búsqueda muestra con un distintivo rojo cuántas están en camino. Haz clic en él para ver cada una con su progreso, el tiempo restante y un botón de cancelar. Cancelar una descarga en curso elimina al instante el archivo `.download` parcial, y cancelar una que está en cola la saca de la fila.

Cada modelo instalado lleva etiquetas: **Chat**, **Code**, **Embedding** o **Images**. Los modelos de embedding y de imágenes nunca se ofrecen como modelo de chat. Un modelo que la app aún no puede ejecutar, como el reconocimiento de voz o la síntesis de voz, no aparece en la lista de descargas.

## Carga en memoria

Draggy carga un modelo solo cuando envías una petición. Mientras el motor arranca, la línea de estado muestra el progreso: copia del modelo a la memoria RAM o de vídeo, lectura del modelo desde el disco, lectura de la petición y preparación del motor.

![Los ajustes de Modelos de Draggy con tres descargas en curso: dos activas con tiempo restante y barra de progreso, una en cola, y una insignia roja con el 3 en el icono de descarga.](shot:app-settings-downloads)

## Windows y Linux

Draggy elige el mejor modelo que cabe en la memoria de vídeo y la RAM juntas y que aún responde a una velocidad útil. Deja libre una parte de cada una: 2 GB o más de la tarjeta en Windows, 1 GB o más en Linux, y al menos 3,5 GB o una quinta parte de la RAM, lo que sea mayor. También cuentan el contexto y la parte del modelo que lee imágenes.

Los pesos que no caben en la tarjeta se leen de la RAM, que es varias veces más lenta. Un modelo denso los lee todos para cada token. Un modelo de mezcla de expertos (MoE) solo lee sus expertos activos, así que puede quedarse casi entero en la RAM. Draggy estima la velocidad según dónde quedan los pesos y descarta un modelo que calcula por debajo de 8 tokens por segundo.

Estas son las elecciones en Windows. Linux deja libre menos memoria de la tarjeta, así que a veces recibe el tamaño siguiente. Menos de 2 GB de memoria de vídeo cuenta como gráficos integrados, que usan la RAM. Con menos de 8 GB de RAM y sin tarjeta, la elección es LFM3 1.7B.

| Memoria de vídeo | 8 GB de RAM | 16 GB de RAM | 32 GB de RAM | 64 GB de RAM |
| --- | --- | --- | --- | --- |
| Ninguna o integrada | Qwen 3.5 4B | Qwen 4 35B, Q1 | Qwen 4 35B | NemoChonk Nano 95B, Q3 |
| 8 GB | Qwen 3.5 9B | Qwen 4 35B, Q3 | Qwen 4 35B | NemoChonk Nano 95B |
| 12 GB | Qwen 4 35B, Q1 | Qwen 4 35B, IQ4 | Qwen 4 35B | NemoChonk Nano 95B |
| 16 GB | Qwen 4 35B, Q2 | Qwen 4 35B, IQ4 | Qwen 4 35B | NemoChonk Nano 95B |
| 24 GB | Muse Glimmer 1.5 30B | Muse Glimmer 1.5 30B | Muse Glimmer 1.5 30B | NemoChonk Nano 95B |

De Q1 a Q5 es la cuantización: un número menor es un archivo más pequeño que sigue con menos fidelidad al modelo original. Sin número, es Q4. La descarga puede ser mayor que la memoria necesaria: entre un tercio y la mitad de un archivo de Qwen 4 35B es una tabla de consulta que se queda en el disco.

La configuración muestra el tamaño de la descarga y ofrece también un modelo más ligero, como máximo de la mitad de tamaño. Los dos necesitan 1,5 veces su tamaño libre en el disco.

## Apple silicon

Un Mac no tiene memoria de vídeo separada. Draggy usa el 67 % de la memoria unificada hasta 36 GB y el 75 % por encima, la cuenta una sola vez y deja el resto al sistema. Un chip Pro, Max o Ultra tiene más ancho de banda de memoria, así que puede ejecutar un modelo denso con el que un chip base respondería despacio.

| Memoria unificada | Base | Pro | Max o Ultra |
| --- | --- | --- | --- |
| Desde 8 GB | Qwen 3.5 4B | Qwen 3.5 4B | Qwen 3.5 4B |
| Desde 16 GB | Qwen 3.5 9B | Qwen 3.5 9B | Qwen 3.5 9B |
| Desde 24 GB | Qwen 4 35B, Q2 | Qwen 4 35B, Q2 | Qwen 4 35B, Q2 |
| Desde 32 GB | Qwen 4 35B, Q3 | Muse Glimmer 1.5 30B, Q3 | Muse Glimmer 1.5 30B |
| Desde 48 GB | Qwen 4 35B | Muse Glimmer 1.5 30B, Q3 | Muse Glimmer 1.5 30B, Q5 |
| Desde 64 GB | NemoChonk Nano 95B, IQ3 | Muse Glimmer 1.5 30B, Q3 | Muse Glimmer 1.5 30B, Q5 |
| Desde 96 GB | NemoChonk Nano 95B | NemoChonk Nano 95B | NemoChonk Nano 95B |
| Desde 256 GB | DeepSeek V4.1 Flash, Q2 | DeepSeek V4.1 Flash, Q2 | DeepSeek V4.1 Flash, Q2 |

En macOS, Draggy solo es compatible con Apple silicon. Los Mac con procesador Intel no son compatibles.

## Leer la cifra de la GPU

`Ajustes → Modelos` muestra, en porcentaje, qué parte de cada modelo cabe en la GPU. Verde significa que cabe el 98 % o más del modelo. Ámbar, del 60 % al 98 %, funciona con una parte del modelo en la CPU, y es más lento. Rojo, por debajo del 60 %, es un tamaño demasiado grande: baja un tamaño.

Un modelo cargado tiene allí un botón **Descargar**, que libera la memoria de vídeo sin borrar nada.

El botón de la papelera borra un modelo, incluso uno que usa un rol. Ese rol pasa entonces a un modelo que quede.

## El modelo auxiliar {#side-model}

**Modelo auxiliar**, en `Ajustes → Modelos`, ejecuta los resúmenes, los títulos y los subagentes rápidos en un segundo motor junto al modelo principal. Draggy lo coloca en la GPU o en la CPU donde quepa, y avisa cuando no hay sitio. **Desactivado** deja ese trabajo al modelo principal.

## El modelo de voz

El [modo de voz](doc:voice) responde con el modelo del chat. Para darle otro, elígelo en `Ajustes → Chat → [Hablar](doc:glossary#talk)`.
