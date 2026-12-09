# BMO: de dónde viene y cómo está montado

<p align="center">
  <img src="img/bmo-exterior.jpg" alt="BMO terminado, con la cara en la pantalla" width="420">
</p>

BMO es un asistente doméstico que corre entero en una Raspberry Pi 5, dentro de una carcasa impresa en 3D con la forma del BMO de *Hora de aventuras*. Este documento cuenta por qué existe, qué decisiones se tomaron por el camino y cómo está construido por dentro. Para instalarlo, ve al [README](../README.md); para el detalle del código, a [architecture.md](architecture.md).

## Por qué

**La idea.** Vi un vídeo en el que alguien montaba un BMO con una Raspberry Pi 5 y IA local ([aquí](https://www.youtube.com/watch?v=l5ggH-YhuAw&t=684s)) y quise hacer el mío.

**El objetivo principal: vigilar a mi gata.** De vez en cuando vomitaba y no sabíamos por qué. Queríamos llevar un registro de cuándo pasaba, así que BMO lleva una cámara que graba 72 horas en bucle, detecta cuándo aparece un gato en imagen (en la NPU Hailo) y avisa por Telegram con una foto. Antes de que el sistema estuviera terminado descubrimos que con cierto pienso dejó de vomitar. El proyecto siguió adelante igualmente, y hoy también distingue qué gato es, lleva un registro del arenero y avisa si los hábitos de un gato cambian de golpe respecto a la semana anterior.

**El objetivo secundario: sustituir a Alexa.** Un asistente que funcione al 100 % en local, sin nube para nada importante, y que sea más listo que Alexa en lo que importa en casa: encender luces, rutinas, la tele.

## Qué salió distinto de lo previsto

La idea inicial era tener un LLM local conversando con fluidez. No era realista. En una Raspberry Pi, incluso con la NPU, un modelo local tarda demasiado y se queda corto para una conversación coherente, y para una casa lo que importa es que «enciende la luz del salón» funcione siempre y al instante.

Por eso BMO es hoy, sobre todo, un **sistema experto con una IA auxiliar**:

1. **Primero, reglas deterministas.** Un saludo, una orden sobre dispositivos, una rutina o una pregunta sobre el tiempo se resuelven sin modelo alguno: se parte la frase en cláusulas, se resuelven los nombres contra un catálogo de habitaciones, dispositivos y rutinas, y se ejecuta. Es instantáneo y predecible.
2. **Después, el LLM como plan B.** Solo lo que no encaja con ninguna regla (charla libre) llega al modelo. En producción es un Qwen2-1.5B con function calling sobre la NPU Hailo-10H; el primer audio de una respuesta libre tarda entre 1,8 y 3,7 s. También hay un motor en CPU (Qwen 2.5-3B), más lento y con mejor conversación.

La charla libre de BMO es, a propósito, la parte menos ambiciosa del proyecto.

## Cómo está montado

### Hardware

| Pieza | Para qué |
|---|---|
| Raspberry Pi 5 (8 GB) | Todo el software |
| Raspberry Pi AI HAT+2 (Hailo-10H) | Detección de gatos y personas, y el LLM rápido |
| ReSpeaker XVF3800 (USB) | Micrófono en array; el haz de ASR es el que entiende Whisper |
| Pantalla HDMI táctil | La cara de BMO |
| Altavoces | La voz |
| Cámara CSI | Vigilancia y vista en directo |
| Sonoff ZBBridge-U | Puente Zigbee con Matter, compartido con Alexa |

La carcasa es un diseño propio hecho con Autodesk Fusion 360: la pantalla ocupa el lugar de la «pantalla» de BMO, y los botones, la cruceta y los brazos y piernas son piezas impresas. El modelo 3D se liberará más adelante.

![BMO abierto por detrás: la pantalla arriba y la cámara en el centro](img/bmo-abierto.jpg)

Por dentro hay bandejas apiladas para repartir las placas y el cableado, con dos ventiladores en la parte superior para sacar el calor de la Pi y la NPU, y un hub USB al fondo.

![Bandejas interiores con los ventiladores arriba](img/bmo-bandejas.jpg)

![Detalle de los altavoces, el micrófono y los ventiladores](img/bmo-detalle.jpg)

### Software

Un único binario en Rust (`bmo-ai`) más unos pocos procesos auxiliares:

- **Voz**: palabra de activación «Bimo» (Vosk, con una gramática cerrada, sin entrenar nada), Whisper para transcribir, Piper para hablar (sidecar en Python).
- **Cara**: dibujada de forma nativa en la pantalla (`bmo-face-display`), con sincronía labial, y la misma en la web a través de un módulo WASM. Tocar la cara también hace que BMO escuche.
- **Domótica**: luces, enchufes e interruptores por Zigbee2MQTT o Matter, con rutinas por horario o por disparador. También maneja una tele Sony BRAVIA (Android TV) y su barra de sonido.
- **Cámaras**: grabación continua de 72 h, detección en la Hailo, identificación de cuál es el gato, eventos de movimiento y personas, y registro del arenero.
- **Interfaces**: una app web (Svelte) y un bot de Telegram con los mismos poderes, incluidas notas de voz.
- **Acceso remoto**: BMO escucha solo en `127.0.0.1`. Fuera de casa se llega por una VPN (Tailscale), que corre en la propia Pi; en casa, por HTTPS con contraseña.

Todo lo importante pasa en local. Lo que sale de casa es poco: Telegram, la consulta del tiempo (Open-Meteo) y, si activas el HTTPS en casa, la API de tu proveedor de DNS para el certificado.

### La app web

Una sola página con cinco pestañas, pensada para usarse desde el móvil.

<table>
<tr><td align="center"><img src="img/app-bmo.jpg" alt="BMO: cara y chat" width="200"><br><sub>BMO: cara y chat</sub></td><td align="center"><img src="img/app-casa.jpg" alt="Casa: dispositivos por habitación" width="200"><br><sub>Casa: dispositivos por habitación</sub></td><td align="center"><img src="img/app-rutinas.jpg" alt="Rutinas" width="200"><br><sub>Rutinas</sub></td><td align="center"><img src="img/app-grabaciones.jpg" alt="Grabaciones: 72 h con los gatos marcados" width="200"><br><sub>Grabaciones: 72 h con los gatos marcados</sub></td></tr>
<tr><td align="center"><img src="img/app-eventos.jpg" alt="Eventos: visitas al arenero por día" width="200"><br><sub>Eventos: visitas al arenero por día</sub></td><td align="center"><img src="img/app-avisos.jpg" alt="Avisos de gatos y Telegram" width="200"><br><sub>Avisos de gatos y Telegram</sub></td><td align="center"><img src="img/app-ajustes.jpg" alt="Ajustes: tema y voz" width="200"><br><sub>Ajustes: tema y voz</sub></td></tr>
</table>

## Cómo se ha hecho

Este es el primer proyecto que considero haber hecho a base de *vibe coding*. He hablado con muchas IA, pasado por varios procesos de diseño, y mi atención directa al código ha sido ocasional, sobre todo para controlar la arquitectura. De vez en cuando paso auditorías de seguridad.

Empezó como un experimento poco cuidado con claves y configuración. Según fue creciendo y viendo que funcionaba, decidí estandarizarlo: ningún dato personal ni claves en el repositorio, todo por variables de entorno, y una instalación que se pueda repetir en otra máquina. Ese es el motivo por el que ahora se puede configurar para otra casa, y también el motivo de que aún queden suposiciones de la mía (idioma, palabra de activación, parte del hardware); están listadas en el README, en «Current limitations».

Que algo compile o pase sus tests no cuenta como terminado: una funcionalidad se da por hecha cuando se ha probado de punta a punta en la Pi.
