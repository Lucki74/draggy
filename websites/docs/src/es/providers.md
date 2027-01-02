---
title: "Proveedores"
description: "Los servidores que ejecutas, los proveedores en la nube con clave de API y los planes que ya pagas."
section: providers
---

Draggy ejecuta modelos en este ordenador por sí mismo. `Ajustes → Proveedores` sirve para añadir más: un servidor que ya tengas en marcha, un proveedor en la nube con clave de API, o un plan de ChatGPT o Claude que ya pagas. Cada uno tiene su propio grupo en esa lista.

## Claves de API

Pulsa **Añadir proveedor** y elige uno: OpenAI, Anthropic, Google Gemini, xAI, DeepSeek, Mistral, Groq, Nebius, Novita, SambaNova, SiliconFlow, OpenRouter y otros, o Custom para cualquier servidor compatible con OpenAI. **Conseguir una clave** abre la página del proveedor para crear una. Pégala en **Clave de API** y pulsa **Probar**.

La página tiene dos paneles: los proveedores a la izquierda, y el que elegiste a la derecha. Un proveedor puede tener varias claves. **Añadir otra clave** añade una, con un nombre opcional, y **Usar** elige la clave que envía Draggy.

La clave se cifra antes de guardarse. Windows protege la clave de cifrado con tu cuenta de usuario; en macOS está en `secrets.key`, en la carpeta de datos de Draggy, y en Linux en el [almacén de claves del sistema](doc:privacy#the-key-on-linux). En ambos solo funciona en el mismo equipo.

## Cuentas

ChatGPT y Claude se conectan con un inicio de sesión en lugar de una clave. Draggy llega a cada plan a través de la herramienta o protocolo de la empresa: Codex para ChatGPT y Claude Code para Claude. La página de inicio de sesión se abre en tu navegador. Draggy no tiene ningún campo de contraseña para estas cuentas.

Al añadir OpenAI o Anthropic te pregunta qué camino quieres: **Iniciar sesión con tu plan** o **Usar una clave de API**.

## Enrutamiento de OpenRouter

OpenRouter envía cada petición a uno de los proveedores de alojamiento que ejecutan el modelo. La sección **Enrutamiento** de su página decide cuál la recibe. Ningún otro proveedor tiene esta sección.

| Modo | Qué pide |
| --- | --- |
| Flex | Primero el más barato, incluida la capacidad flex, más lenta. Si falla, se prueban los demás |
| Equilibrado | Lo que elija OpenRouter |
| Nitro | Primero el más rápido, incluida la capacidad prioritaria, que puede costar más |
| Exacto | Los que mejor manejan las llamadas a herramientas |
| Personalizado | El nivel de servicio y el orden que tú pongas |

Cambiar el nivel de servicio o el orden pasa el modo a Personalizado. La misma sección limita el precio, la velocidad y la espera, elige qué proveedores de alojamiento se permiten y en qué orden, y puede reservar las peticiones a los que no guardan datos o no entrenan con ellos. Una regla puede dejar un modelo sin proveedor, y entonces la petición falla.

Las reglas valen para todos los modelos de OpenRouter. Para darle a un modelo las suyas, elígelo en **Estas reglas se aplican a**. La lista contiene los modelos de tu selector. El modo también se cambia desde el selector de modelo de un chat.

**Lo que envía Draggy** muestra los campos exactos que se añaden a la petición. La generación de imágenes no usa estas reglas.

## Dónde va cada cosa

| Grupo | Dónde se ejecuta el modelo | Qué cuesta |
| --- | --- | --- |
| En este ordenador | Este ordenador | Nada |
| Claves de API | Los servidores del proveedor | Cada solicitud, facturada por el proveedor |
| Cuentas | Los servidores de la empresa | Los límites de tu plan |

Lo que envía cada uno, y a quién, está en la [página de privacidad](doc:privacy).
