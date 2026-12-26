fn main() -> std::io::Result<()> {
    let models = std::path::Path::new("models");
    for file in [
        "palm_detection_mediapipe_2023feb.onnx",
        "handpose_estimation_mediapipe_2023feb.onnx",
        "face_detector.onnx",
        "face_landmarks_detector.onnx",
    ] {
        let size = models.join(file).metadata()?.len();
        println!("{file} ({size} bytes)");
    }
    Ok(())
}
