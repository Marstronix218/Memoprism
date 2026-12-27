fn main() {
    // `scripts/fetch-llama.sh` fills this directory before `tauri dev` and
    // `tauri build`; creating it empty lets plain `cargo` builds and tests run
    // without the download. Such builds report the model runtime as missing.
    std::fs::create_dir_all("resources/llama").expect("create resources/llama");
    tauri_build::build()
}
