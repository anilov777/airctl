# airctl

Move the mouse with a hand and speak short commands on Windows 11 or macOS.
After setup, airctl runs offline. It doesn’t save recordings, transcripts,
command history or usage statistics. No sign-in is required.
See [what airctl can access and how to check it](PRIVACY.md).

Start in preview mode. Check the skeleton and the voice indicator before enabling
input. The active window receives clicks, typing and shortcuts. Speech recognition
can mishear a word, and a gesture or a nearby voice can trigger an unintended action.

## Windows 11 (x64)

Install [Rust](https://rustup.rs/) with the stable MSVC toolchain, Visual Studio
Build Tools with Desktop development with C++, a Windows SDK, CMake and LLVM
(including libclang). Enable camera and microphone access for desktop apps under
Settings > Privacy & security. In PowerShell in the repository folder run

```powershell
.\scripts\download_models.ps1
$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
cargo +stable-x86_64-pc-windows-msvc build --release --locked
.\target\release\airctl.exe --dry-run --hud
```

Change the LLVM path if you installed it elsewhere. If Windows blocks the setup
script, run `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\download_models.ps1`
after reviewing the script. Quit from the tray. For normal use run
`.\target\release\airctl.exe` without the preview flags.

If you built airctl before this update, run
`cargo +stable-x86_64-pc-windows-msvc clean --release -p whisper-rs-sys`
once before rebuilding. This replaces the older, slower speech library.

## macOS (Apple silicon or Intel)

Install the Xcode command line tools with `xcode-select --install`,
[stable Rust](https://rustup.rs/) and CMake. Then run

```sh
./scripts/download_models.sh
cargo build --release --locked
./target/release/airctl --dry-run --hud
```

In System Settings > Privacy & Security, allow Camera and Microphone for airctl
or the terminal that launched it. Allow Accessibility to control the pointer and
keyboard. Quit from the menu bar and restart after changing permissions.
For normal use run `./target/release/airctl`.

## Controls

Normal startup leaves the preview hidden. Use the tray or menu bar icon to
pause or resume tracking, toggle the HUD overlay, reload settings, or quit.
Closing the preview only hides it. `--dry-run` disables all keyboard and mouse
output. `--hud` opens the preview at launch. `--no-voice` skips the microphone.
Pause blocks gestures and voice commands while the camera watches for a resume
gesture. Quit to turn off the camera and microphone.

Resize the preview by dragging a corner. **Gestures** shows a quick guide.

### Steer with one finger

**Finger steering** starts on. Rest your elbow and keep your hand in view.
Hold up just your index finger, slightly bent, until **Hand action** says
**Resting**. Tilt left or right, straighten a little to go up, or bend a
little to go down. Hold the tilt to keep moving. Return to the resting
position to stop. A bigger tilt moves faster.

For a small button, **raise your middle finger next to your index finger**
when the pointer reaches it. This holds the pointer in place. Dip and lift
your index for a left click or your middle finger for a right click.
Lower your middle finger and let your index settle before steering again.
To set a new resting position, lower your hand out of view and bring it back.
Turn off **Finger steering** to follow your fingertip directly.

Select **Sensitivity** to pause input and adjust the controls with your mouse.
Choose **Done** to resume. Changes last for this session. **Reset** restores
the defaults. Reloading settings restores your configured values.

- **Speed** controls distance. Try 1.00× for precision or 2.00× to cover
  more screen with smaller movements. The default is 1.45×.
- **Direct to Smooth** controls how the pointer moves between camera frames.
  Start at 70%. Move toward Direct for a quicker response or toward Smooth
  for smaller steps. At 0% the pointer moves as soon as each position arrives.
- **Air taps** lets you click without a pinch. Turn it off to use pinches only.

The white ring marks your index fingertip. To reposition your hand without
moving the cursor, lower it out of frame and bring it back with fingers open.
When you finish scrolling or zooming, the next pointing position picks up
where the cursor stopped.

The FPS counter measures new preview frames displayed each second. A 500 Hz
monitor can refresh much faster than a webcam delivers new hand positions.
airctl looks for faster supported camera modes. It moves the pointer in small
steps while it analyzes the next frame and catches up faster during quick
sweeps. It stops at the measured target. A faster display cannot remove
the delay from the camera and hand detection.

### How airctl chooses an action

**To tap like a mouse**, keep your index and middle fingers close together.
Keep your thumb clear and palm steady. Dip one finger toward your
palm or the camera and lift it again. The pointer holds still once airctl
detects the dip. A green **L** marks your index finger for a left click.
A gold **R** marks your middle finger for a right click. The click happens
on lift. A dip must last at least two camera frames and come back up within
about a third of a second. Moving both fingers or losing sight of your hand
cancels the tap. Try a slightly longer dip if the camera misses very fast taps.

**Pinches** still work with air taps on. A pinch must appear in at least two frames,
so very quick taps can be missed. Watch **Hand action** in the preview.
When it says **Release to click**, open your fingers to click or move your
whole hand with the pinch held to start a drag. A steady hold of more than
250 ms also starts a drag. If two fingers touch the thumb at once, separate
them before trying again.

Spread your fingers into a wide V and move up or down to scroll. These checks use the
current gesture in memory. They do not learn a personal profile or save
your movements. Use `--dry-run --hud` to try the gestures without sending input.

**Two-hand zoom** is on by default. Without a voice selection, focus the app you want to zoom.
Show both hands before pinching thumb and index on each hand. Spread them
apart to zoom in or bring them together to zoom out. Release either pinch
to stop. This uses the active app’s Ctrl +/− shortcuts on Windows or
Command +/− on macOS. Apps without these shortcuts may behave differently.
An open second hand lets you keep pointing. Both pinches together take
over for zoom. Open your hands to resume. Turn off **Two-hand zoom** in the
preview or launch with `--no-zoom` for one-hand controls only.

| Action | How to do it |
| --- | --- |
| Move | Tilt your index finger and hold. Return it to rest to stop. |
| Left-click | Dip and lift your index finger or briefly pinch thumb and index. |
| Drag | Pinch thumb and index and move your whole hand. Release to drop. |
| Right-click | Dip and lift your middle finger or briefly pinch thumb and middle. |
| Scroll | Make a V with index and middle fingers, curl the other two and move vertically. |
| Pause or resume | Hold a fist for 1.5 seconds, then open your hand. |

### Select a window or tab by voice

1. Point at the window or the tab label. Say **“select this window”**,
   **“select this whole application”** or **“select this tab”**. Keep the
   target visible while you speak. airctl uses the spot you pointed at when
   you started talking. It brings the window forward when the system allows it.
2. Wait for **Window selected** or **Tab selected**. The pointer stays still.
   Make an L with your thumb and index finger and curl the other fingers.
   Or frame a box with both hands, keeping both wrists in view. You can also
   pinch with both hands and move them together or apart.
3. **Make the box smaller to zoom in. Make it bigger to zoom out.**
   The gold outline shows the box. Relax your hands to stop zooming.
   You can also say **“zoom in”**, **“zoom out”** or **“normal size”**.
   These use the app’s own zoom controls. Some apps do not support them.
4. Say **“minimize the selected application”** to hide that window.
   Say **“restore the selected window”** to bring it back. Selecting an
   application picks one window. Minimizing a tab hides its whole window.
5. Say **“clear selection”** or press **Clear selection** in the preview to
   return to normal pointer control. Pausing and reloading also clear it.

Some apps do not let airctl select their tabs. In that case select the window
instead. airctl never clicks a guessed tab location. If you change windows or
tabs, zoom stops until the selected target is in front again or you reselect it.
In preview-only mode, you can practice the box without changing any window.

Face the camera and speak one phrase at a time. The microphone stream is open
while voice is enabled. Recognition needs a front-facing mouth above the opening
threshold for at least 150 milliseconds. Closing your mouth for 400 milliseconds
ends the phrase. Looking away or losing tracking can discard it. Pause between
phrases and keep each under 28 seconds.

Say **copy**, **paste**, **undo**, **switch window**, **close window**, **scroll up**,
**scroll down**, **press enter**, **mute** (system volume), or **pause**.
Say **type** followed by your text to dictate. Check the result before sending.
Resume with the tray or a fist.

## Settings

The defaults work without a settings file. To customize them, create the
folder and copy [settings.example.toml](settings.example.toml) to
`~/.config/airctl/config.toml` (on Windows, `%USERPROFILE%\.config\airctl\config.toml`).
If the file already exists, edit it directly. Choose **Reload Config** to apply
changes. A bad edit leaves the previous settings in use. airctl reads this
file and never writes to it.

- `camera = 0` selects the first camera. Increase it to try another.
- `finger_steering = false` starts in direct pointing mode. The preview switch
  lasts until you quit or reload. Choosing the palm in settings also starts
  with finger steering off.
- `voice = false` disables microphone capture. `mouth_threshold = 0.10` is the
  inner lip gap divided by mouth width. Raise it if listening starts too easily.
- Under `[gestures]`, set `palm_cursor = true` to follow the middle knuckle.
  A higher `sensitivity` reaches the edges with less movement. Set
  `smoothing` from 0 to 100 or set `air_taps = false` for pinches only. Increase
  `pinch` for less finger contact or `scroll_step` for slower scrolling.
  Lower `min_cutoff` for steadier small movements. Raise `beta` for quicker turns.
- Add lines to the existing `[macros]` section. Use a new phrase on the left
  and one of the commands above on the right. Macros cannot run shell commands.

```toml
[macros]
"next app" = "switch window"
"my sign off" = "type Best wishes, Sam"
```

## Models and acceleration

The setup scripts check every download against a pinned SHA-256 hash.
They save the models and native ONNX Runtime library in `models/`.
Keep that folder beside the executable when moving it, or set `AIRCTL_MODELS`
to its full path. Use only a trusted folder since the app loads native code from it.
For a larger English speech model pass `-Voice base` on Windows or `base` on
macOS to the setup script and set `voice_model = "base"` in the settings.

The default uses the CPU. Add the matching flag to the build command for graphics
acceleration. The app falls back to CPU if the graphics provider fails. Use
`--cpu` to force it.

| Platform | Setup | Build flag |
| --- | --- | --- |
| Windows DirectML | Run the script with `-Runtime directml` | `--features directml` |
| Windows CUDA | Install matching CUDA 12 and cuDNN 9 libraries, then use `-Runtime cuda` | `--features cuda` |
| macOS Core ML | Use the normal download | `--features coreml` |

The hand models come from [OpenCV Zoo](https://github.com/opencv/opencv_zoo),
the face models from [MediaPipe Face Landmarker](https://huggingface.co/t9749/mediapipe-face-landmarker-onnx),
and the English speech models from [whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp).
The scripts also install [ONNX Runtime](https://github.com/microsoft/onnxruntime).
The app uses one Rust executable with these local files.

## Tests

Run `cargo test --locked --all-features` and
`cargo clippy --locked --all-features --all-targets -- -D warnings`.
The automatic tests use synthetic input and do not move the mouse or require a webcam.
After downloading the models, run `cargo run --locked -- --check-models --cpu` to
load them and check a blank frame without starting the camera or microphone.

## License

Copyright © 2026 anilov777. The airctl source code is available under the
[MIT License](LICENSE). You can use, change and share it with the copyright
and license notice. Dependencies, models and optional graphics libraries
have their own terms. See [the download list](scripts/models.txt) and
[the list of Rust dependencies](Cargo.lock).
