# airctl

Control your pointer with a webcam and speak commands on your own computer.
The app uses local models. The downloads run separately and stay in the ignored models folder.

## Windows 11 (x64)

Install stable Rust for MSVC, Visual Studio Build Tools with Desktop development with C++,
the Windows SDK, CMake and LLVM. In PowerShell from this folder, run

```powershell
.\scripts\download_models.ps1
$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
cargo build --locked
```

## macOS (Intel or Apple silicon)

Install Xcode command line tools, stable Rust and CMake. From this folder run

```sh
./scripts/download_models.sh
cargo build --locked
```

The scripts check each download against a known SHA-256 hash. The hand models come
from [OpenCV Zoo](https://github.com/opencv/opencv_zoo), the face models from
[MediaPipe Face Landmarker](https://huggingface.co/t9749/mediapipe-face-landmarker-onnx),
and the English voice model from [whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp).
The scripts also install [ONNX Runtime](https://github.com/microsoft/onnxruntime) beside the models.
