---
title: "Mensajes de error"
description: "Los mensajes de error que puede mostrar Draggy, lo que significa cada uno y qué hacer después."
---

## Motor local {#engine}

### Draggy no pudo llegar a su motor de modelos {#engine-unreachable}

El motor se detuvo o fue bloqueado antes de poder responder.

#### Qué significa

Draggy arrancó el motor y luego no pudo conectarse a él. El motor se ha detenido, casi siempre porque se quedó sin memoria a mitad de camino, o porque algo del ordenador bloqueó la conexión. Esa conexión nunca sale de tu máquina.

#### Qué hacer

- Envía el mensaje otra vez. Draggy vuelve a arrancar el motor por ti.
- Si sigue ocurriendo, lo más probable es que el modelo sea demasiado grande para la memoria que tienes. Mira [no hay memoria suficiente](doc:error#out-of-memory).
- Comprueba que un cortafuegos o un antivirus no bloquee las conexiones entre Draggy y `127.0.0.1`.

### No se pudo arrancar el motor de modelos {#engine-would-not-start}

Draggy no pudo lanzar el motor y no dio ninguna otra razón.

#### Qué significa

Draggy usa un pequeño programa, el motor, para ejecutar los modelos. Lanzarlo falló y nada dijo por qué. La causa habitual es que el programa falta, o que un software de seguridad lo puso en cuarentena o lo bloqueó.

#### Qué hacer

- Reinicia Draggy y vuelve a intentarlo.
- Busca `llama-server` en la cuarentena de tu software de seguridad y permítelo.
- Si el motor ha desaparecido, inicia un modelo local: Draggy descarga primero el motor desde GitHub. Si esa descarga falla, comprueba que este ordenador puede acceder a `github.com` y vuelve a iniciar el modelo.

### El modelo tardó demasiado en cargar {#load-timeout}

El motor no estuvo listo en el tiempo que Draggy concede.

#### Qué significa

Draggy espera a que el motor termine de cargar un modelo, más tiempo cuanto mayor es el archivo: entre 30 segundos y 3 minutos. Si el modelo no está listo para entonces, Draggy se rinde en lugar de dejarte esperando.

La causa habitual es un modelo cercano al tamaño de tu memoria, o mayor, de modo que el ordenador se pasa el tiempo intercambiando en lugar de cargar. Un disco lento, o un antivirus que analiza un archivo recién descargado, provocan lo mismo.

#### Qué hacer

- Inténtalo de nuevo. La segunda carga puede ser más rápida.
- Elige un modelo más pequeño, o cierra antes otros programas pesados.
- Si pasa con todos los modelos, mira [no hay memoria suficiente](doc:error#out-of-memory).

### El motor se detuvo mientras cargaba el modelo {#engine-stopped-loading}

El motor terminó durante la carga, y las palabras que siguen al código de salida dicen por qué.

#### Qué significa

El motor arrancó y luego se cerró antes de terminar de cargar el modelo. El mensaje acaba con el código de salida y las últimas palabras del propio motor, y esa es la parte que dice qué falló.

#### Qué hacer

- Si las palabras mencionan la memoria, mira [no hay memoria suficiente](doc:error#out-of-memory).
- Si mencionan una arquitectura desconocida, mira [el motor aún no admite este modelo](doc:error#unsupported-architecture).
- Si mencionan el archivo, mira [el archivo del modelo está dañado](doc:error#damaged-model-file).
- Si no, envíanos esas palabras junto con tu registro; la última sección de abajo explica cómo.

### Se arrancó otro modelo primero {#another-model-started}

Elegir un segundo modelo mientras se cargaba el primero abandonó el primero.

#### Qué significa

Draggy ejecuta un solo modelo a la vez. Si eliges otro modelo, o envías un mensaje con otro seleccionado, mientras el primero aún se está cargando, se abandona la primera carga para que la petición más reciente pueda usar el motor. Este mensaje se refiere a la carga abandonada.

#### Qué hacer

- No se ha roto nada. Espera a que termine de cargar el último modelo que elegiste.
- Vuelve a enviar el mensaje cuando lo haya hecho.

### Otro programa está usando el puerto del motor {#port-in-use}

El motor escucha en un puerto local que otra cosa está ocupando.

#### Qué significa

Draggy habla con su motor por el puerto `11435` de tu propio ordenador. Otro programa está ocupando ese puerto, así que el motor no puede arrancar. A menudo es una segunda copia de Draggy, o un motor que quedó en marcha tras un fallo.

#### Qué hacer

- Cierra cualquier otra copia de Draggy, sal de Draggy por completo y ábrelo otra vez.
- En Windows, `netstat -ano | findstr :11435` muestra qué proceso ocupa el puerto. En macOS y Linux lo hace `lsof -i :11435`.
- Reiniciar el ordenador limpia cualquier resto.

### No hay memoria suficiente para ejecutar el modelo {#out-of-memory}

El modelo y su contexto no caben en la memoria disponible, y cómo hacer que quepan.

#### Qué significa

Un modelo necesita sitio para sus pesos y para el contexto que va procesando, en la memoria de tu tarjeta gráfica o, si no la hay, en la memoria del sistema. El motor pidió más de lo que había libre y se le denegó.

#### Qué hacer

- Elige un modelo más pequeño, o una cuantización menor del mismo. Las tablas de la [documentación](doc:models) muestran qué cabe en qué hardware.
- Baja la **Ventana de contexto** en `Ajustes → Modelos`.
- Cierra los programas que usan la tarjeta gráfica, como juegos, editores de vídeo y otras herramientas de IA, y vuelve a intentarlo.

### El motor aún no admite este modelo {#unsupported-architecture}

El modelo pertenece a una familia que esta versión del motor no puede ejecutar.

#### Qué significa

Todo modelo pertenece a una familia, su arquitectura, y el motor tiene que saber ejecutarla. Un modelo publicado después de la versión del motor que usa Draggy puede ser de un tipo que el motor nunca ha visto, y se niega a cargarlo.

#### Qué hacer

- Actualiza Draggy. El motor es una versión de llama.cpp, y el soporte para una familia nueva llega en versiones más recientes.
- Elige un modelo de una familia que el motor ya ejecute, como los de las tablas de modelos de la documentación.

### El motor no pudo leer una llamada a una herramienta {#tool-call-unreadable}

Una llamada a una herramienta de la conversación está mal formada, y cómo superarlo.

#### Qué significa

Un modelo usa una herramienta escribiendo una llamada estructurada: el nombre de la herramienta y sus argumentos. El motor revisa cada llamada de la conversación antes de responder, y cuando una está mal formada, por ejemplo sin tipo o con argumentos que no puede interpretar, rechaza toda la petición en lugar de adivinar.

La llamada defectuosa puede ser la que el modelo acaba de escribir, o una que ya está en el historial del chat, en cuyo caso volver a enviar falla de la misma manera.

#### Qué hacer

- Envía el mensaje otra vez. Un tropiezo aislado normalmente no se repite.
- Empieza un chat nuevo si sigue fallando. Así se quita del historial la llamada mal formada.
- Usa un modelo más grande, o desactiva algunas herramientas. Un modelo pequeño con muchas herramientas activadas puede no llamarlas con fiabilidad.

### El motor informó de un problema que Draggy no reconoce {#unknown-engine-error}

El motor dijo algo que Draggy todavía no sabe explicar.

#### Qué significa

El motor informó de un problema para el que Draggy aún no tiene una explicación en palabras sencillas. El mensaje repite las palabras del propio motor después de *informó de un problema*, para que no se te oculte nada.

#### Qué hacer

- Envía el mensaje otra vez, y empieza un chat nuevo si se repite.
- Prueba con otro modelo. Si el problema sigue a un modelo concreto, es ese modelo.
- Busca las palabras del motor y cuéntanoslas abajo. Cada una de la que tengamos noticia puede explicarse aquí.

### No hay memoria suficiente para el motor colibri {#colibri-out-of-memory}

El modelo necesita más memoria de la que este ordenador tiene libre, y cómo liberar algo.

#### Qué significa

colibri es el motor de Draggy para los modelos grandes Mixture-of-Experts que no caben en memoria. Lee partes del modelo desde tu unidad, por eso va lento. Este ordenador no tiene memoria libre suficiente para el modelo elegido, así que el motor se negó a cargarlo.

#### Qué hacer

- Cierra otros programas, sobre todo los que usan mucha memoria, y vuelve a intentarlo.
- Baja la **Ventana de contexto** en `Ajustes → Modelos`.
- Elige un modelo más pequeño. Las tablas de [la documentación](doc:models) muestran qué cabe en qué hardware.

### Esta versión de colibri no puede ejecutar el modelo {#colibri-unsupported-model}

El modelo elegido necesita una versión de colibri más nueva o distinta de la instalada.

#### Qué significa

colibri es el motor de Draggy para los modelos grandes Mixture-of-Experts. Cada versión solo puede ejecutar algunos modelos. El modelo que elegiste necesita una versión más nueva o distinta de la instalada, así que el motor se negó a cargarlo.

#### Qué hacer

- Elige otro modelo en `Ajustes → Modelos`.

### Windows bloqueó el motor colibri {#colibri-blocked-by-windows}

Los ajustes de seguridad de Windows impidieron que el motor arrancara, y cómo permitirlo.

#### Qué significa

colibri es el motor de Draggy para los modelos grandes Mixture-of-Experts. Windows se negó a iniciarlo. Puede que el Control inteligente de aplicaciones esté activado, y bloquea los programas que no reconoce. Draggy no cambia ese ajuste, así que el motor sigue bloqueado hasta que Windows lo permita.

#### Qué hacer

- Abre Seguridad de Windows y busca un elemento bloqueado que mencione colibri. Si está, permítelo.
- El Control inteligente de aplicaciones es un ajuste de Windows. Revísalo en Seguridad de Windows si quieres cambiar cómo trata los programas nuevos.
- Reinicia Draggy y vuelve a intentarlo.

### No hay memoria suficiente para el modelo de imagen {#image-out-of-memory}

El modelo de imagen necesita más memoria de la que hay libre, y cómo hacerle sitio.

#### Qué significa

Un modelo de imagen necesita su propia memoria mientras dibuja. El modelo de chat, u otros programas, pueden estar usando la mayor parte. Draggy comprueba el requisito antes de cargar el modelo de imagen y se detiene si no hay suficiente libre.

#### Qué hacer

- Descarga el modelo de chat de la memoria, o cierra los programas que usan la tarjeta gráfica, y vuelve a intentarlo.
- Elige un modelo de imagen más pequeño.
- Reinicia el ordenador para liberar la memoria que retienen programas anteriores.

### No se pudo arrancar el motor de imágenes {#image-engine-would-not-start}

Draggy no pudo arrancar el motor de imágenes, o este se detuvo al arrancar o al dibujar.

#### Qué significa

El motor de imágenes es un programa distinto del motor de chat. Draggy no pudo arrancarlo, o se detuvo durante la carga o el dibujo. Cuando se conoce la causa, el mensaje la nombra tras el texto de arriba.

#### Qué hacer

- Vuelve a intentarlo. Reinicia Draggy si sigue fallando.
- Si el mensaje nombra una biblioteca como `libgomp.so.1` en Linux, instálala y reinicia Draggy. El paquete se llama `libgomp1` en Debian y Ubuntu, y `libgomp` en Fedora.
- Si el mensaje dice que falta una biblioteca pero no la nombra, reinstala el motor de imágenes en `Ajustes → Modelos`.
- Comprueba que el software de seguridad no haya puesto el motor en cuarentena. Permítelo y vuelve a intentarlo.

### Este procesador no puede ejecutar el motor de imágenes {#image-engine-unsupported-cpu}

Al procesador le falta una instrucción que necesita el motor de imágenes, así que no puede funcionar aquí.

#### Qué significa

El motor de imágenes usa una instrucción del procesador que esta CPU no tiene. No puede funcionar en este ordenador, sean cuales sean los ajustes.

#### Qué hacer

- La generación de imágenes necesita un ordenador con un procesador más nuevo.
- El chat de texto no se ve afectado, porque el motor de imágenes es independiente del motor de chat.

## Archivos de modelo {#models}

### No se pudo abrir un archivo que el modelo necesita {#missing-model-file}

Falta una parte del modelo en la carpeta de modelos.

#### Qué significa

El modelo, o un archivo del que depende, no está donde Draggy lo espera. Puede haberse movido o borrado a mano, o haberlo quitado una herramienta de limpieza o un antivirus.

#### Qué hacer

- Elimina el modelo en `Ajustes → Modelos` y descárgalo de nuevo, para que cada archivo que necesita vuelva a su sitio.
- No saques archivos de la carpeta de modelos. Draggy los encuentra por su nombre y por dónde están.

### Falta una parte de un modelo dividido {#model-parts-missing}

Un modelo guardado en varios archivos necesita todos ellos.

#### Qué significa

Los modelos muy grandes se guardan en varios archivos, con nombres como `model-00001-of-00004.gguf`. El motor abre él mismo las demás partes y no puede arrancar si falta alguna en la carpeta. Draggy las comprueba antes de arrancar, y esto es lo que encontró que faltaba.

#### Qué hacer

- Elimina el modelo en `Ajustes → Modelos` y descárgalo de nuevo para tener todas las partes. Una descarga a medias deja ausentes las últimas partes.
- Si copiaste los archivos a mano, copia todas las partes, no solo la primera.

### El archivo del modelo está dañado o incompleto {#damaged-model-file}

El archivo no se puede leer como un modelo, normalmente porque una descarga se cortó.

#### Qué significa

El motor lee un archivo de modelo desde su primer byte, y encontró algo que no es un modelo válido, o un archivo que termina antes de tiempo. Lo habitual es que una descarga se interrumpiera, que el disco se llenara, o que el archivo no sea en absoluto un modelo `.gguf`.

#### Qué hacer

- Elimina el modelo en `Ajustes → Modelos` y descárgalo de nuevo.
- Comprueba que el disco tiene espacio. La descarga necesita el tamaño completo del modelo.
- Para el motor llama, solo funcionan los archivos `.gguf`. Otros formatos hay que convertirlos antes.

### El modelo todavía se está cargando {#model-still-loading}

El motor está leyendo el modelo en memoria y aún no puede responder.

#### Qué significa

Un modelo tiene que leerse del disco a la memoria antes de poder responder, y uno grande tarda un rato. Hasta que termina, el motor responde que está cargando. No pasa nada malo.

#### Qué hacer

- Espera un momento y vuelve a enviar el mensaje.
- Si nunca termina, mira [el modelo tardó demasiado en cargar](doc:error#load-timeout).

### Este modelo no puede leer imágenes {#image-not-supported}

Por qué se rechaza una imagen adjunta y cómo conseguir un modelo que sí pueda leerla.

#### Qué significa

Un modelo solo puede mirar una imagen si tiene a su lado un segundo archivo, llamado proyector de imagen. Draggy descarga ese archivo junto con el modelo cuando el repositorio lo tiene, y arranca el modelo con él. Cuando el motor no puede cargar el proyector, Draggy arranca el modelo sin él para que el chat de texto siga funcionando. A partir de ahí el modelo no puede recibir imágenes, y enviar una se rechaza con este mensaje.

#### Por qué puede que el proyector no se cargue

El motor entiende un conjunto fijo de tipos de proyector. Un proyector de un tipo que no conoce se rechaza. Unos pocos modelos incluyen uno que solo una versión modificada de llama.cpp sabe leer, y lo dicen en su propia página. Draggy usa la versión estándar de llama.cpp, así que esos modelos sirven para texto pero no para imágenes.

#### Qué hacer

- Envía el mensaje otra vez sin la imagen. El modelo sigue funcionando para texto.
- Elige otro modelo con visión en la lista de `Ajustes → Modelos`.
- Reiniciar Draggy, o descargar el modelo de nuevo, hace que Draggy pruebe el proyector otra vez. Vale la pena hacerlo tras actualizar Draggy.

### La conversación es demasiado larga para el modelo {#context-too-long}

El mensaje ya no cabe en la ventana de contexto del modelo, y cómo hacerle sitio.

#### Qué significa

Cada modelo tiene una ventana de contexto: la cantidad de texto que puede tener presente a la vez. Tus mensajes, sus respuestas, los resultados de las herramientas y los archivos adjuntos cuentan todos. Esta petición es más grande que la ventana con la que se arrancó el motor, así que la rechazó.

#### Qué hacer

- Empieza un chat nuevo. El anterior sigue en tu historial.
- Baja el límite de compactado en `Ajustes → Modelos` para que Draggy resuma antes los mensajes antiguos.
- Sube la **Ventana de contexto** en el mismo sitio. Una ventana más grande necesita más memoria, así que un modelo que cabía con holgura puede dejar de caber. Si pasa, mira [no hay memoria suficiente](doc:error#out-of-memory).
- Adjunta menos cosas a la vez. Un archivo largo o un pegado enorme pueden llenar por sí solos una ventana pequeña.

### colibri no pudo leer el modelo del disco {#colibri-disk-read}

El motor no pudo leer los archivos del modelo desde la unidad, y qué comprobar.

#### Qué significa

colibri es el motor de Draggy para los modelos grandes Mixture-of-Experts. Lee partes del modelo desde la unidad que contiene la carpeta de modelos mientras funciona. La lectura falló a medias, así que el motor no pudo cargar el modelo. La unidad puede estar desconectada o ser poco fiable, o puede que otro programa tenga el archivo en uso.

#### Qué hacer

- Comprueba que la unidad que contiene la carpeta de modelos está conectada y vuelve a intentarlo.
- Cierra los programas que puedan estar analizando o bloqueando el archivo del modelo y vuelve a intentarlo.
- Si sigue fallando, elimina el modelo en `Ajustes → Modelos` y descárgalo de nuevo.

### Los archivos del modelo no están en un formato que colibri lee {#colibri-model-format}

Los archivos del modelo elegido no coinciden con un formato que colibri pueda cargar, y cómo conseguir una copia que funcione.

#### Qué significa

colibri es el motor de Draggy para los modelos grandes Mixture-of-Experts, y lee un único formato de modelo. Los archivos del modelo elegido están dañados, incompletos o no están en ese formato, así que el motor no pudo abrirlos como un modelo.

#### Qué hacer

- Elimina el modelo en `Ajustes → Modelos` y descárgalo de nuevo.
- Comprueba que la descarga terminó. Una descarga cortada puede dejar archivos que no se abren.
- Si copiaste los archivos a mano, sustitúyelos por una descarga nueva.

### El modelo de imagen no coincidió con su suma de comprobación {#image-model-damaged}

El modelo de imagen descargado no pasó su suma de comprobación, así que Draggy lo eliminó.

#### Qué significa

Draggy comprueba cada modelo de imagen descargado con una suma de comprobación. Este no coincidió, así que el archivo está incompleto o se modificó, y Draggy lo eliminó.

#### Qué hacer

- Descarga el modelo de imagen de nuevo en `Ajustes → Modelos`.
- Comprueba que la unidad tiene espacio. Una unidad llena puede cortar una descarga.
- Si vuelve a fallar, inténtalo más tarde con una conexión estable.

## Proveedores {#providers}

### No se pudo contactar con el proveedor {#provider-unreachable}

Por qué Draggy no recibió respuesta, o solo una parte, de un proveedor en la nube o de un servidor local, y qué revisar.

#### Qué significa

Draggy envió el mensaje al proveedor y no recibió nada: ninguna conexión, un nombre que no se resolvió, o un servidor que no estaba escuchando. Con un proveedor en la nube suele ser la red. Con un servidor local como Ollama o LM Studio, suele ser que el servidor no está en marcha.

La conexión también puede cortarse mientras se escribe la respuesta. El texto que ya llegó se queda en el chat, y la respuesta indica que falló la conexión.

#### Qué hacer

- Comprueba que este ordenador está conectado a internet y vuelve a enviar el mensaje.
- Con un servidor local, arráncalo y pulsa **Buscar** en `Ajustes → Proveedores`.
- Con un servidor personalizado, revisa su **Dirección** en **Avanzado**, en la fila del proveedor.
- Una VPN, un proxy o un cortafuegos puede bloquear un proveedor y no otros. Prueba sin él.

### El proveedor no envió nada durante mucho tiempo {#provider-silent}

Por qué Draggy dejó de esperar una respuesta, y qué hacer.

#### Qué significa

La conexión con el proveedor estaba abierta, pero no llegaba nada. Draggy espera diez minutos a un proveedor en la nube y una hora a un servidor en una dirección tuya, como Ollama o LM Studio. Cualquier señal de vida reinicia la espera, así que un modelo que piensa mucho tiempo no se corta mientras su proveedor dé señales. El texto que ya llegó se queda en el chat.

#### Qué hacer

- Envía el mensaje de nuevo. Si sigue pasando, puede que el proveedor tenga problemas: prueba con otro modelo.
- Con un servidor tuyo, busca un error en su ventana o en su registro, y reinícialo si está bloqueado.
- Un ordenador lento tarda más en leer una conversación larga. Un chat nuevo o un modelo más pequeño responde antes.

### El proveedor no aceptó la clave de API {#provider-invalid-key}

Por qué un proveedor rechaza la clave que envía Draggy, y cómo poner una que funcione.

#### Qué significa

El proveedor respondió, pero rechazó la clave. Puede estar mal copiada, revocada, o ser de otro proveedor o de otro proyecto en el mismo.

#### Qué hacer

- Crea una clave nueva en la web del proveedor y cópiala entera.
- En `Ajustes → Proveedores`, abre el proveedor, pega la clave nueva en **Clave de API** y pulsa **Probar**.
- Si la prueba muestra modelos, la clave funciona. Vuelve a enviar el mensaje.

### La cuenta del proveedor no tiene saldo {#provider-no-credit}

Por qué un proveedor deja de responder cuando la cuenta se queda sin saldo o sin cuota, y qué hacer.

#### Qué significa

La clave es válida, pero la cuenta que hay detrás no tiene saldo, ni cuota, ni método de pago. El proveedor cobra las claves de API por uso, aparte de cualquier suscripción que tengas con él.

#### Qué hacer

- Abre la página de facturación en la web del proveedor y añade saldo o un método de pago.
- Si pagas ChatGPT o Claude, inicia sesión con ese plan en lugar de una clave, en `Ajustes → Proveedores`.
- O elige un modelo de este ordenador en el menú de modelos. No cuesta nada.

### El proveedor está limitando las peticiones {#provider-rate-limited}

Por qué un proveedor pide a Draggy que vaya más despacio, y cuánto esperar.

#### Qué significa

El proveedor limita cuántas peticiones o cuánto texto puede enviar una cuenta por minuto. Draggy ya esperó y lo volvió a intentar. El límite seguía alcanzado, así que paró en lugar de insistir.

#### Qué hacer

- Espera un minuto y vuelve a enviar el mensaje.
- Una tarea larga en Code envía muchas peticiones. Un nivel superior en la web del proveedor sube el límite.
- O cambia por ahora a otro proveedor o a un modelo de este ordenador.

### El proveedor no ofrece este modelo {#provider-model-not-found}

Por qué un proveedor ya no reconoce un modelo, y cómo elegir otro.

#### Qué significa

El proveedor no reconoció el nombre del modelo. Los proveedores retiran y renombran modelos, y algunos solo están abiertos a ciertas cuentas.

#### Qué hacer

- Elige otro modelo en el menú de modelos.
- En `Ajustes → Proveedores`, abre el proveedor y pulsa **Probar** para traer su lista actual.
- Desmarca ahí el modelo para que deje de salir en los menús.

### El modelo no puede usar herramientas {#provider-tools-unsupported}

Por qué un servidor rechaza una petición que ofrece herramientas, y dónde desactivarlas para un modelo.

#### Qué significa

Draggy envió al modelo sus herramientas, como la búsqueda web y la ejecución de comandos, y el servidor las rechazó. Algunos modelos nunca aprendieron a llamar herramientas, y algunos servidores necesitan que actives la llamada a herramientas, como vLLM con `--enable-auto-tool-choice` o llama.cpp con `--jinja`.

#### Qué hacer

- Si el servidor puede llamar herramientas, actívalo y vuelve a enviar el mensaje.
- Si no, abre `Ajustes → Proveedores`, abre el proveedor y desactiva **Herramientas** junto al modelo. Code funciona entonces en **Solo planificar** con ese modelo.
- O elige un modelo que sepa usar herramientas.
- Si el mensaje dice que el modelo no acepta herramientas con un nivel de razonamiento, pon el razonamiento en **Desactivado** o **Auto**.

### La conversación es demasiado larga para este modelo {#provider-context-too-long}

Por qué un proveedor rechaza una conversación que pasa del límite del modelo, y cómo seguir.

#### Qué significa

Cada modelo lee una cantidad fija de texto a la vez. La conversación, con sus archivos y los resultados de las herramientas, ha pasado de lo que admite este modelo.

#### Qué hacer

- Empieza un chat nuevo. Un resumen breve del anterior suele bastar para seguir.
- Adjunta solo los archivos de los que trata la pregunta.
- O elige en el menú de modelos uno con un contexto mayor.

### El proveedor rechazó la petición {#provider-refused}

Por qué un proveedor se niega a responder, y qué cambia el resultado.

#### Qué significa

Los controles de seguridad del propio proveedor detuvieron la petición. Cada proveedor fija sus reglas, que pueden ser más estrictas que el modelo por sí solo. Draggy no filtra nada aquí.

#### Qué hacer

- Reformula la petición, o explica para qué es.
- Prueba otro proveedor, o un modelo de este ordenador.

### El proveedor no está disponible en tu región {#provider-region-unavailable}

Por qué un proveedor no da servicio en algunos países, y qué queda para usar.

#### Qué significa

El proveedor no da servicio al país o región de donde parece venir tu conexión. Es su decisión, y Draggy no tiene forma de sortearla.

#### Qué hacer

- Usa otro proveedor que dé servicio en tu región.
- O usa un modelo de este ordenador. No necesita ningún proveedor.

### El proveedor informó de un problema {#provider-unknown-error}

Qué hacer cuando un proveedor falla de una forma que Draggy no reconoce.

#### Qué significa

El proveedor devolvió un error para el que Draggy no tiene artículo. El mensaje muestra sus propias palabras tras su nombre, y suelen decir qué falló.

#### Qué hacer

- Lee las palabras del proveedor en el mensaje y vuelve a enviarlo.
- Mira la página de estado del proveedor.
- Si sigue pasando, abre una incidencia en GitHub con esas palabras, sin tu clave.

## Cuentas de inicio de sesión {#accounts}

### La cuenta tiene la sesión cerrada {#account-signed-out}

Por qué deja de funcionar una sesión de ChatGPT o Claude, y cómo volver a iniciarla.

#### Qué significa

Draggy llega a los planes de ChatGPT y Claude a través de la herramienta de cada empresa, con la sesión de tu cuenta. Esa sesión terminó: caducó, se revocó desde la página de seguridad de la cuenta, o cambió la contraseña.

#### Qué hacer

- En `Ajustes → Proveedores`, en Cuentas, vuelve a iniciar sesión.
- El navegador abre la página de inicio de sesión de la empresa. Draggy no tiene campo de contraseña para estas cuentas.

### El plan ha agotado su cupo por ahora {#account-limit-reached}

Por qué un plan de ChatGPT o Claude deja de responder un rato, y cuándo vuelve.

#### Qué significa

Un plan trae un cupo por cada periodo, fijado por la empresa. Se ha agotado. Cuando la empresa dice cuándo se renueva, el mensaje da la hora.

#### Qué hacer

- Espera a que se renueve y vuelve a enviar el mensaje.
- Para ChatGPT, la fila en `Ajustes → Proveedores` muestra cuánto se ha usado de cada periodo.
- Mientras tanto, elige otro modelo en el menú: otro proveedor, o uno de este ordenador.

### No se pudo iniciar la herramienta de la cuenta {#account-runtime-unavailable}

Por qué no arrancó la herramienta que da acceso a un plan de ChatGPT o Claude, y cómo ponerla en marcha.

#### Qué significa

Cada plan funciona a través de la herramienta de la empresa: Codex para ChatGPT y Claude Code para Claude. Draggy la descarga una vez, la primera vez que inicias sesión. Esta vez la herramienta faltaba, la descarga falló, o se detuvo varias veces seguidas.

#### Qué hacer

- Comprueba que este ordenador está conectado a internet, espera un momento y vuelve a enviar el mensaje.
- Cierra sesión y vuelve a iniciarla en `Ajustes → Proveedores`. Al iniciar sesión se trae la herramienta si falta.
- Un programa de seguridad puede bloquear un programa recién descargado. Permítelo y vuelve a intentarlo.

## Sigue sin funcionar {#still-stuck}

`Ajustes → Diagnóstico → Abrir carpeta de registros` contiene los registros. Para informar de un fallo, `Ajustes → Diagnóstico → Exportar diagnóstico` guarda un archivo zip con ellos. Sustituye tu carpeta personal y tu nombre de usuario, pero revísalo antes de compartirlo. [Abre una incidencia](https://github.com/Lucki74/draggy/issues/new?template=bug_report.yml) con el mensaje que has visto y ese archivo, o lee [Resolución de problemas](doc:troubleshooting).
