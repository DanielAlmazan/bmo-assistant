# Voz local — OpenWakeWord

## Garantía de ejecución local

El camino de voz no necesita red una vez provisionado:

```text
ReSpeaker USB → VAD local (+ energía XVF3800 opcional) → OpenWakeWord ONNX local → Whisper
→ LLM local → TTS local → altavoz
```

OpenWakeWord corre en `scripts/venv_wakeword/bin/python` como un worker
persistente, separado del TTS que usa Python 3.13.
Rust le pasa frames PCM de 80 ms por `stdin`; el worker devuelve una detección
por `stdout`. No abre puertos, no descarga modelos ni necesita claves durante
la ejecución. Sus artefactos efímeros se guardan bajo
`data/cache/openwakeword/`.

## Pausa previa y VAD del ReSpeaker

La escucha exige por defecto 700 ms de silencio antes de aceptar «Bimo» y abre
una ventana de 1.2 s al inicio de la intervención. Así, «me gustaría que Bimo
apagara la luz» no debe activar BMO en mitad de la frase, mientras que una
pausa antes de «Bimo, apaga la luz» sí lo hace. Se ajusta en `[audio]`:

```toml
wake_word_min_silence_ms = 700
wake_word_detection_window_ms = 1200
```

El XVF3800 USB 2.0.10 expone además `AEC_SPENERGY_VALUES`: cuatro niveles de
energía de voz, incluido el haz seleccionado automáticamente para ASR. BMO
puede leerlo por USB cada 200 ms como confirmación de voz antes de enviar audio
a OpenWakeWord. Es una consulta de 17 bytes; no crea procesos, no interviene en
la captura de audio y el VAD local continúa siendo el respaldo inmediato.

Para dar al servicio acceso al dispositivo sin ejecutarlo como `root`, instala
una única regla udev y reconecta el ReSpeaker:

```bash
sudo install -m 0644 deploy/udev/99-respeaker-xvf3800.rules \
  /etc/udev/rules.d/99-respeaker-xvf3800.rules
sudo udevadm control --reload-rules
```

Después activa el monitor:

```toml
[audio.respeaker_vad]
enabled = true
minimum_energy = 0.0
poll_interval_ms = 200
```

Si se desconecta el micrófono, la regla todavía no se ha aplicado o el control
USB devuelve un error, se registra un único aviso y BMO continúa con el VAD
local. Nunca hay `sudo` en el runtime.

## Assets persistentes

1. Instala `openwakeword` y sus dependencias en `scripts/venv_wakeword` mientras la
   Raspberry tenga red. Esta es una operación de provisionado, no de runtime:

   ```bash
   python3.11 -m venv scripts/venv_wakeword
   scripts/venv_wakeword/bin/python -m pip install --only-binary=:all: \
     -r scripts/requirements-wakeword.txt
   ```

   Python 3.13 no sirve actualmente porque `tflite-runtime` no publica wheel
   para esa versión en aarch64; por eso el worker está separado del TTS.
2. Entrena un modelo para las frases «Bimo», «Hey, Bimo» y «Oye, Bimo» y guarda
   el ONNX resultante como `models/wakewords/bmo_es.onnx`.
3. Cambia `[wake_word]` en `config.toml`:

```toml
engine = "openwakeword"
openwakeword_model_path = "models/wakewords/bmo_es.onnx"
sensitivity = 0.65
```

El modelo puede ser binario y aceptar las tres variantes; el evento interno se
etiquetará como `BMO`. No se usan `.ppn`, cuenta de Picovoice ni AccessKey.

## Datos para entrenar

OpenWakeWord permite generar los positivos de forma sintética; para un modelo
robusto, complementa el entrenamiento con muestras y negativos reales.

| Conjunto | Dónde grabarlo | Objetivo |
| --- | --- | --- |
| Positivos | Varios equipos y voces; una parte con el ReSpeaker | Diversidad de acentos, velocidad y distancia al decir las tres frases. |
| Negativos | Principalmente en la habitación final con el ReSpeaker | Conversación, TV, música, TTS de BMO, electrodomésticos y silencios sin la frase. |
| Validación | Solo ReSpeaker, separado del entrenamiento | Medir falsos positivos y fallos en la instalación real. |

Grabar desde otro equipo es válido y recomendable para añadir variedad. Pero no
sustituye a probar ni a recopilar negativos con el ReSpeaker: su ganancia,
beamforming y acústica doméstica determinan el comportamiento de producción.

Los clips personales no van al repositorio. Guárdalos, si se necesitan, bajo
`data/cache/wakeword/` durante la preparación; el único artefacto de runtime
es el modelo final en `models/wakewords/`.

## Prueba física

Al arrancar deben aparecer:

```text
Resampling microphone input from 44100 Hz to 16000 Hz
Local OpenWakeWord detector enabled
Orchestrator running — waiting for wake word...
```

Di «Bimo, qué hora es» de forma continua. Debe aparecer una detección, después
`Command after 'BMO' ready`, una transcripción de Whisper y la respuesta de TTS.
Repite con las tres variantes, con TV/música y tras dejar BMO hablando. Comprueba
también que «me gustaría que Bimo apagara la luz» no despierta el asistente y
que una pausa de unos 700 ms antes de «Bimo» sí. No se considerará P1 cerrada
hasta medir estos casos en la Raspberry.
