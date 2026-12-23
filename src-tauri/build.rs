use std::path::Path;
use std::process::Command;

/// The ONNX Runtime that picture search runs on. Microsoft's own build of `onnxruntime.dll`
/// is put in the installer (see `bundle.resources` in tauri.conf.json); it is not kept in the
/// repository (20 MB), so the first build on a machine downloads it.
const ORT_VERSION: &str = "1.32.0";

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if let Err(e) = onnxruntime(Path::new("resources")) {
            panic!(
                "couldn't get onnxruntime.dll: {e}\nPut the files `onnxruntime.dll`, `LICENSE` and `ThirdPartyNotices.txt` from \
                 https://github.com/microsoft/onnxruntime/releases/download/v{ORT_VERSION}/onnxruntime-win-x64-{ORT_VERSION}.zip \
                 into src-tauri/resources/ by hand."
            );
        }
    }
    tauri_build::build()
}

fn onnxruntime(dir: &Path) -> Result<(), String> {
    let marker = dir.join(format!("onnxruntime-{ORT_VERSION}.txt"));
    let files = ["onnxruntime.dll", "LICENSE", "ThirdPartyNotices.txt"];
    if marker.is_file() && files.iter().all(|f| dir.join(f).is_file()) {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let out = std::env::var("OUT_DIR").map_err(|e| e.to_string())?;
    let zip = Path::new(&out).join("onnxruntime.zip");
    let name = format!("onnxruntime-win-x64-{ORT_VERSION}");
    let url = format!("https://github.com/microsoft/onnxruntime/releases/download/v{ORT_VERSION}/{name}.zip");
    // Windows has curl and a tar that reads zip files.
    let system = Path::new(&std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("System32");
    run(Command::new(system.join("curl.exe")).args(["-L", "--fail", "--retry", "3", "-sS", "-o"]).arg(&zip).arg(&url))?;
    run(Command::new(system.join("tar.exe")).arg("-xf").arg(&zip).arg("-C").arg(&out).args([
        format!("{name}/lib/onnxruntime.dll"),
        format!("{name}/LICENSE"),
        format!("{name}/ThirdPartyNotices.txt"),
    ]))?;
    let from = Path::new(&out).join(&name);
    std::fs::copy(from.join("lib").join("onnxruntime.dll"), dir.join("onnxruntime.dll")).map_err(|e| e.to_string())?;
    for f in &files[1..] {
        std::fs::copy(from.join(f), dir.join(f)).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_file(&zip);
    std::fs::write(&marker, format!("ONNX Runtime {ORT_VERSION}, from {url}\n")).map_err(|e| e.to_string())
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("{cmd:?}: {e}"))?;
    status.success().then_some(()).ok_or_else(|| format!("{cmd:?} failed ({status})"))
}
