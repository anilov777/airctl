# What airctl does with your data

airctl runs on your computer. It has no account, analytics service, crash
reporter, update checker or server. It does not save images, audio, face or
hand coordinates, transcripts, command history or usage statistics. It does
not send them to the developer or to a speech service.

## While airctl is running

| Input | What happens |
| --- | --- |
| Camera | The [camera](src/camera.rs) and [vision code](src/vision.rs) use recent frames in memory to locate hands and measure mouth opening. The preview shows the live image when you open it. |
| Gestures | The [gesture rules](src/gestures.rs) compare finger positions, palm movement and elapsed time in memory. [Air taps](src/gestures/tap.rs) compare a fingertip with its knuckle to tell which finger dipped. The [pointer](src/motion.rs) keeps its current movement in memory. These controls do not train a model or create a personal movement history. |
| Microphone | When voice is enabled, the microphone stream stays open. The [mouth check](src/gate.rs) starts buffering sound in memory on a possible opening. After 150 ms facing the camera above the threshold, the phrase qualifies for recognition. Closing your mouth for 400 ms ends it. Short false starts are discarded. |
| Speech | The [speech worker](src/audio.rs) uses a local model. A phrase is limited to 28 seconds. Audio waiting for recognition stays in a bounded queue. The worker releases its decoding state after each phrase. |
| Words | The [command router](src/commands.rs) recognizes built-in actions and your optional macros. The preview briefly shows the action name. For typed text it shows only “Dictation”. |
| Window selection | airctl keeps the pointer position with a spoken phrase in memory so “this” refers to where you pointed. For a selection it asks [Windows](src/window/windows.rs) or [macOS](src/window/macos.rs) which window or tab is there. It keeps a temporary reference to control that window and check which tab is active. It does not read page text, collect window titles or take screenshots. Clear the selection, pause, reload or quit to release it. |
| Mouse and keyboard | [Desktop controls](src/input.rs) send clicks, keys and dictated text to the active application. The receiving app may save or send them. Copy and paste use system shortcuts, so clipboard history and sync settings still apply. |

The mouth check looks for movement and position. It cannot verify who spoke.
Nearby speech may be recognized while your mouth is open.

- Use `--dry-run --hud` to see tracking without sending clicks or keys or changing windows.
  This mode still uses the camera and, by default, the microphone.
- Add `--no-voice` to keep airctl from opening the microphone.
- Hiding the preview leaves tracking active. Pause stops desktop input and
  discards pending speech. The camera stays on for the resume gesture and
  the microphone stream can remain open.
- Choose **Quit** from the tray or menu bar to stop both devices.

## Files and network access

**Installation.** Building downloads dependencies. The separate
[Windows](scripts/download_models.ps1) and [macOS](scripts/download_models.sh)
setup scripts download model and runtime files into `models/`. GitHub,
Hugging Face and, for some Windows options, NuGet receive normal download
requests, including your IP address. The scripts verify the files against
fixed hashes. airctl never runs these scripts or fetches missing files.

**Normal use.** airctl makes no network requests. The [startup code](src/runtime.rs)
switches off [ONNX Runtime telemetry](https://docs.rs/ort/2.0.0-rc.12/ort/environment/struct.EnvironmentBuilder.html#method.with_telemetry)
before loading a model and stops if it cannot apply that setting. The app has
no file logger. Startup and device errors can appear on screen or in a terminal.

**Optional settings.** [Settings](src/config.rs) are read from
`~/.config/airctl/config.toml` if present. airctl uses built-in defaults
otherwise. Previous versions may have created this file. It can contain
macros you wrote. Keep it private and avoid putting secrets in macros.
The app does not create, edit or delete it.

**System limits.** Live processing requires temporary memory. Releasing a
buffer does not guarantee that every byte has been erased. Your operating
system or drivers may independently manage swap, device access records,
graphics caches or crash dumps. airctl cannot control those or the storage
policies of the app receiving your input.

For example, on one Windows test PC the background run had no writes.
Opening the preview caused two writes from NVIDIA components loaded into
the process. The graphics driver wrote 8 bytes to `nvAppTimestamps` and
the capture component wrote 73 bytes to `CaptureCore.log`. We checked
the destinations and the components responsible, without inspecting the
contents. Your drivers and system settings can differ.

## Check it yourself

1. Build from source and finish downloading the models. Disconnect from the
   network and start the app with `--dry-run --hud`. Try a gesture and a
   spoken command. Recognition should work offline.
2. Check airctl’s network activity in Windows Resource Monitor or macOS
   Activity Monitor. On Windows, filter Process Monitor to `airctl.exe`
   to inspect file writes. On macOS, use `fs_usage` to inspect file activity.
3. Quit. Check that no settings file appeared, or compare an existing file
   with its original contents. Run `cargo test --locked --all-features` to
   check first launch, settings reload, hidden dictation and the audio gate.
