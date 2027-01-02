---
title: "Chat y Code"
description: "Dos lados, cada uno con su historial, su modelo y sus ajustes."
section: use
---

<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>X</kbd> (<kbd>⌘</kbd><kbd>Shift</kbd><kbd>X</kbd> en macOS) cambia entre uno y otro.

Lo que ajustas en un lado no llega al otro. Code trabaja dentro de una sola carpeta y muestra cada cambio como una diferencia.

|  | Chat | Código |
| --- | --- | --- |
| Conversaciones | Historial de chat, en [proyectos](doc:chat-projects) si quieres | Sesiones, una lista por proyecto |
| Archivos | Lo que escribió para ti | La carpeta del proyecto |
| Modelo | El suyo | El suyo, o el mismo que Chat |
| Herramientas | Web, navegador, documentos | Archivos, comandos, código, git, planes |
| Voz | Hablar | No disponible aquí |

## La zona de escritura

| Control | Qué hace |
| --- | --- |
| Desactivado / Bajo / Medio / Alto / Máximo | Cuánto piensa el modelo. Desactivado apaga el razonamiento en lugar de pedir menos. |
| Activado / Desactivado | Si puede buscar en la web. |
| Nombre del modelo | El modelo que responde. <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>I</kbd> (<kbd>⌘</kbd><kbd>Shift</kbd><kbd>I</kbd> en macOS) abre el menú de modelos. **Añadir a favoritos** muestra un modelo bajo **Favoritos** en ese menú. |
| Sin límites | Quita las reglas de seguridad del prompt del sistema de este chat. Consulta abajo. |
| Rueda de contexto | Cuánto se ha llenado la ventana. Haz clic para ver el desglose. |

Escribe `/` para los comandos: `/new`, `/model`, `/compact`, `/settings`, `/web`, `/think`, `/voice`, `/files`, `/image`, o cualquier [habilidad](doc:glossary#skill) activada. `/permissions`, `/memory` e `/init` funcionan solo en Code.

Una imagen que pegas o adjuntas aparece como tarjeta en el compositor, y puedes quitarla antes de enviar.

**Sin límites** pide que confirmes antes, porque las respuestas pueden ser entonces dañinas, ofensivas o falsas. Solo quita las reglas de seguridad del prompt del sistema de ese chat. Con un modelo en la nube, el modelo o su proveedor pueden seguir negándose. Con un modelo local, Draggy también busca en Hugging Face una versión sin negativas y ofrece descargarla. Si no hay ninguna, **Crear** hace una en este equipo con Heretic: descarga los pesos completos del modelo y varios GB de herramientas de Python, necesita una GPU que quepa el modelo completo y puede tardar una hora o más. **Cambiar solo el prompt** omite la descarga.

## Preguntas interactivas

Cuando el modelo necesita que elijas o aclares algo, pregunta en una tarjeta del chat. Eliges una respuesta o varias, o escribes la tuya. Una pregunta en varias partes tiene una barra para pasar a la siguiente parte, enviar u omitir.

## Ver las llamadas a herramientas

Cada llamada a una herramienta aparece mientras el modelo aún la escribe, con su nombre y sus argumentos en filas de clave y valor. La escritura de un archivo largo se muestra en una caja pequeña que sigue la última línea. Cuando una llamada termina, una línea tenue dice qué resultó, por ejemplo el número de resultados o de líneas. Las llamadas a herramientas de solo lectura se ejecutan en paralelo. Al terminar la respuesta, el trabajo del turno se pliega en una fila de resumen, y un clic la vuelve a abrir. Los pasos se quedan en el chat cuando lo vuelves a abrir.

Un turno no tiene límite de llamadas a herramientas. Sigue hasta que el modelo responde o tú lo detienes. Un [subagente](doc:glossary#subagent) sigue parándose tras 75 peticiones al modelo, y un modelo en [colibri](doc:glossary#colibri) tras 6.

## Subagentes {#subagents}

El modelo puede pasar una tarea independiente, como una búsqueda amplia, a un subagente. Un subagente empieza con un contexto vacío y solo las herramientas que el modelo le da. No puede editar archivos ni ejecutar comandos salvo que el modelo lo permita, y nunca en modo plan. Devuelve un resumen, no sus pasos. Cada uno aparece como tarjeta en la respuesta. **Detener el subagente** en la tarjeta detiene solo ese subagente, y la respuesta sigue sin él. **Abrir la conversación** en la tarjeta muestra lo que hace el subagente. Mientras se ejecuta puedes escribirle un mensaje allí, y lo lee después de su paso actual. Cuando termina, su conversación es solo de lectura.

`Ajustes → Código → Subagentes` los desactiva y fija cuántos se ejecutan a la vez y cuántos puede iniciar una respuesta, sin límite por defecto. El que puede editar archivos se ejecuta solo. Con un modelo en este equipo se ejecutan de uno en uno.

Debajo, **Modelos de los subagentes** tiene tres filas, **Débil**, **Medio** y **Fuerte**, cada una con un modelo de un proveedor. El modelo elige una fila para cada subagente: una débil para una consulta sencilla, una fuerte para un razonamiento difícil. Una fila que dejas en **Igual que el modelo activo** usa el modelo del chat. Draggy ejecuta uno de sus propios modelos a la vez, así que solo aparecen modelos de los proveedores.

## Cola de mensajes

Mientras se genera una respuesta, escribe un seguimiento y pulsa <kbd>Enter</kbd> para añadirlo a la respuesta en curso. Pulsa <kbd>Ctrl</kbd>+<kbd>Enter</kbd> para ponerlo en cola para el siguiente turno, o <kbd>Ctrl</kbd>+<kbd>Mayús</kbd>+<kbd>Enter</kbd> para interrumpir y enviar al instante. En macOS, pulsa <kbd>⌘</kbd> en lugar de <kbd>Ctrl</kbd>. Los mensajes en cola se guardan, así que siguen ahí tras reiniciar. Una nota de guía se puede retirar con **Retirar y editar** antes del siguiente turno, y luego cambiarla.

## Volver a un mensaje {#rewind}

**Volver a este mensaje**, en un mensaje que enviaste, lleva el chat y sus archivos de vuelta a ese mensaje. Una vista previa lista los archivos que van a cambiar. **Volver atrás** lo aplica.

Se deshacen los cambios en archivos hechos después del mensaje y se borra su respuesta, como si la hubieras detenido antes de que respondiera. La respuesta anterior y todo lo que sigue quedan tras las flechas de versión de esa respuesta. Solo se deshacen los cambios hechos con las herramientas de archivos del agente. Lo que hizo un comando, como `npm install`, se queda.

Un archivo cambiado fuera del chat desde entonces aparece como **Editado fuera del chat**, y el botón pasa a ser **Sobrescribir y volver atrás**, porque volver atrás reemplaza tu edición. Si un cambio ya no se puede deshacer, la vuelta atrás se rechaza y no cambia nada. El botón está desactivado mientras se escribe una respuesta.

Guardar la edición de un mensaje que enviaste también vuelve a ese mensaje: se deshacen los cambios en archivos hechos después de él y luego se envía el mensaje editado. Si hay cambios que deshacer, primero se abre la misma vista previa y no cambia nada hasta que la confirmes. La redacción anterior y todo lo que sigue quedan tras las flechas de versión del mensaje. Editar está desactivado mientras se escribe una respuesta.

**Bifurcar el chat desde aquí** copia en cambio el chat hasta un mensaje en un chat nuevo. Los cambios hechos en el chat original no se pueden deshacer desde la copia.

## Dibujos y escenas 3D {#drawings}

Pide un gráfico, una tarjeta, un diseño de página o una escena 3D, y el modelo puede dibujarlo directamente en el chat. Un dibujo funciona separado del resto de Draggy y no carga nada de la web.

En Linux y macOS funcionan los botones y las partes móviles de un dibujo. En Windows están desactivados por ahora: allí una escena 3D se queda quieta y puedes girarla a mano.

## Exportar conversaciones

**Exportar…** en el menú de sesión de la barra lateral abre **Exportar el chat**. Elige un **Formato**, Markdown (`.md`), HTML (`.html`) o PDF (`.pdf`), y si incluir **Incluir las llamadas a herramientas** e **Incluir el razonamiento**. El archivo también contiene las diferencias de código y las métricas de generación.

**Archivo de sesión**, en **Más**, guarda un archivo con todo lo que muestra el chat: cada mensaje y sus versiones anteriores, los resultados de las herramientas, los adjuntos y el contenido de los archivos que el agente leyó o cambió. Deja fuera las claves de API, los ajustes, los permisos que diste y las copias guardadas para **Deshacer**. Revisa el archivo antes de compartirlo, porque contiene lo que contenían esos archivos. **Abrir un chat desde un archivo de sesión (.draggy-session)**, un botón arriba de la barra lateral, abre uno.

## Cuando una conversación se alarga {#long-conversations}

Cuando una respuesta alcanza el límite de contexto y el modelo tiene espacio, Draggy pasa la ventana al siguiente tamaño y sigue escribiendo. Cuando el espacio libre baja a una cuarta parte de lo que el modelo puede retener, o a 50 000 tokens en una ventana grande, Draggy resume la parte antigua de la conversación, y la conversación sigue. Las instrucciones, las herramientas, la memoria y las habilidades cuentan para ese punto. En los modelos de pago en la nube, se limita a 64 000 tokens, salvo que pongas un límite. Si un proveedor no dice cuánto puede retener su modelo, Draggy resume en ese tope, en tu límite, o cuando el proveedor rechaza un mensaje por demasiado largo. Un servidor que corta la conversación sin avisar nunca rechaza nada, así que ponle un límite.

`/compact` lo hace ahora. `/compact-limit 20k` mueve el punto, y `auto` lo devuelve a su sitio.
